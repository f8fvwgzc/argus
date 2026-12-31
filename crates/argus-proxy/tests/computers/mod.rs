//! Computers of a team: daemons in one process, each with a data folder, a Codex home and a
//! checkout of the same repository of its own, linked over loopback (lab mode). The programs
//! they start are scripts: the test that uses this has `bin()`, which gives [`programs`].

#![allow(dead_code)] // No test needs all of it.

use argus_proxy::server::{serve as serve_here, Config, Daemon, Serving};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// A folder with these scripts, by name, first on PATH, and an empty home folder. Every test
/// of a file calls this before anything else: the variables are the whole process's, and
/// they are set once while no other test of the file reads them.
pub fn programs(scripts: &[(&str, &str)]) -> &'static Path {
    static BIN: OnceLock<PathBuf> = OnceLock::new();
    BIN.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap().keep().canonicalize().unwrap();
        let (bin, home) = (dir.join("bin"), dir.join("home"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        for (name, script) in scripts {
            // Written by another process: this one must not hold a program open for writing
            // while a test in another thread starts one.
            let mut sh = Command::new("sh")
                .args(["-c", "cat > \"$1\" && chmod +x \"$1\"", "sh"])
                .arg(bin.join(name))
                .stdin(Stdio::piped())
                .spawn()
                .unwrap();
            sh.stdin.take().unwrap().write_all(script.as_bytes()).unwrap();
            assert!(sh.wait().unwrap().success());
        }
        std::fs::write(
            home.join(".gitconfig"),
            "[user]\n\tname = Dev\n\temail = dev@example.com\n",
        )
        .unwrap();
        let path = std::env::var_os("PATH").unwrap();
        let dirs = std::iter::once(bin.clone()).chain(std::env::split_paths(&path));
        std::env::set_var("PATH", std::env::join_paths(dirs).unwrap());
        std::env::set_var("HOME", home);
        // As if a shell had started this process: the user's own one is not asked for more.
        std::env::set_var("SHLVL", "1");
        bin
    })
}

pub fn git(dir: &Path, args: &[&str]) -> String {
    let mut git = Command::new("git");
    git.arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "Dev")
        .env("GIT_AUTHOR_EMAIL", "dev@example.com")
        .env("GIT_COMMITTER_NAME", "Dev")
        .env("GIT_COMMITTER_EMAIL", "dev@example.com")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // As the daemon starts its programs: not while it looks at open files, which would cost
    // this process a connection.
    let git = argus_core::process::spawn(&mut git).unwrap();
    let out = git.wait_with_output().unwrap();
    let error = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "git {args:?}: {error}");
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

/// A UDP port nothing has right now.
pub fn free_port() -> u16 {
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    socket.local_addr().unwrap().port()
}

/// Whether nothing is bound to the UDP port on loopback.
pub fn is_free(port: u16) -> bool {
    std::net::UdpSocket::bind(("127.0.0.1", port)).is_ok()
}

/// The link as the tests want it: this computer may link to itself, and nothing waits long.
pub fn fast() -> argus_team::TeamOptions {
    argus_team::TeamOptions {
        link: argus_team::Options {
            lab: true,
            redial: Duration::from_millis(200),
            join_poll: Duration::from_millis(100),
            ..argus_team::Options::default()
        },
        pace: argus_team::Pace {
            tick: Duration::from_millis(40),
            check: Duration::from_millis(100),
            repeat: Duration::from_millis(300),
            away: Duration::from_secs(5),
            restart: Duration::from_millis(300),
            ..argus_team::Pace::default()
        },
    }
}

pub type Answer = (u16, Value);

pub fn read(response: ureq::http::Response<ureq::Body>) -> Answer {
    let status = response.status().as_u16();
    let body = response.into_body().read_to_vec().unwrap();
    (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
}

/// One computer: a daemon that listens, its folders, and the one project it knows.
pub struct Computer {
    pub _dir: tempfile::TempDir,
    pub root: PathBuf,
    pub repo: PathBuf,
    pub data: PathBuf,
    pub daemon: Arc<Daemon>,
    pub serving: Serving,
    pub base: String,
    pub agent: ureq::Agent,
}

impl Drop for Computer {
    fn drop(&mut self) {
        // The link is closed with the runs: its port is free for the next test.
        self.daemon.end_runs();
        self.serving.end();
    }
}

impl Computer {
    /// A computer with a repository of its own, or with a clone of another one's.
    pub fn new(clone_of: Option<&Path>) -> Computer {
        let computer = Computer::folders(clone_of);
        computer.serve()
    }

    /// The folders alone: a repository, a Codex home that knows it, and an empty data folder.
    pub fn folders(clone_of: Option<&Path>) -> Unserved {
        super::bin();
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let (work, day) = (root.join("work"), root.join("codex/sessions/2026/01/01"));
        let repo = work.join("cart-demo");
        std::fs::create_dir_all(&work).unwrap();
        std::fs::create_dir_all(&day).unwrap();
        std::fs::create_dir_all(root.join("data")).unwrap();
        match clone_of {
            Some(other) => {
                git(&work, &["clone", "-q", other.to_str().unwrap(), "cart-demo"]);
            }
            None => {
                std::fs::create_dir_all(&repo).unwrap();
                git(&repo, &["init", "-q", "-b", "main"]);
                std::fs::write(repo.join("cart.rs"), "fn total() {}\n").unwrap();
                git(&repo, &["add", "."]);
                git(&repo, &["commit", "-q", "-m", "Add the cart"]);
            }
        }
        let meta = json!({
            "timestamp": "2026-01-01T00:00:00.000Z", "type": "session_meta",
            "payload": { "id": "thread-1", "timestamp": "2026-01-01T00:00:00.000Z", "cwd": repo,
                         "originator": "codex_cli_rs", "source": "cli" }
        });
        std::fs::write(
            day.join("rollout-2026-01-01T00-00-00-00000000-0000-0000-0000-000000000001.jsonl"),
            format!("{meta}\n"),
        )
        .unwrap();
        Unserved { dir, root, repo }
    }

    pub fn get(&self, path: &str) -> Value {
        let ask = || self.agent.get(format!("{}{path}", self.base)).call();
        // macOS can take the connection while another program looks at open files (see
        // `argus_core::process::spawn`). To read a second time does no harm.
        let answer = ask().or_else(|e| match e {
            ureq::Error::Io(_) => ask(),
            other => Err(other),
        });
        let (status, body) = read(answer.unwrap_or_else(|e| panic!("GET {path} at {}: {e}", self.base)));
        assert_eq!(status, 200, "GET {path}: {body}");
        body
    }

    pub fn try_post(&self, path: &str, body: Value) -> Answer {
        let request = self.agent.post(format!("{}{path}", self.base));
        let request = request.header("Content-Type", "application/json");
        read(request.send(body.to_string()).unwrap())
    }

    pub fn post(&self, path: &str, body: Value) -> Value {
        let (status, answer) = self.try_post(path, body);
        assert_eq!(status, 200, "POST {path}: {answer}");
        answer
    }

    /// The only project this computer knows.
    pub fn project(&self) -> String {
        self.get("projects")["projects"][0]["id"].as_str().unwrap().to_string()
    }

    /// Switch the link on, on loopback and on a port of its own.
    pub fn link_on(&self, name: &str) -> u16 {
        let port = free_port();
        let body = json!({ "on": true, "address": "127.0.0.1", "port": port, "device_name": name });
        let team = self.post("team", body);
        assert_eq!(
            (&team["on"], &team["listening"]),
            (&json!(true), &json!(true)),
            "{team}"
        );
        port
    }

    pub fn me(&self) -> String {
        self.get("team")["fingerprint"].as_str().unwrap().to_string()
    }

    /// The answer of a graph tool to a CLI that works in `root`.
    pub fn tool(&self, root: &Path, name: &str, arguments: Value) -> String {
        let url = self.base.replace("/argus/api/", "/mcp");
        let call = json!({ "jsonrpc": "2.0", "id": 1, "method": "tools/call",
                           "params": { "name": name, "arguments": arguments } });
        let request = self
            .agent
            .post(format!("{url}?repo={}", root.display()))
            .header("Content-Type", "application/json");
        let (_, answer) = read(request.send(call.to_string()).unwrap());
        let text = answer["result"]["content"][0]["text"].as_str();
        text.unwrap_or_else(|| panic!("{answer}")).to_string()
    }

    /// The issue once its run has ended.
    pub fn ended(&self, id: &str) -> Value {
        until("the run ends", || {
            let board = self.get("board");
            let mut issues = board["issues"].as_array().unwrap().iter();
            let issue = issues.find(|i| i["id"] == id).unwrap().clone();
            (issue["run"]["state"] != "running").then_some(issue)
        })
    }
}

/// A computer whose daemon was not opened yet.
pub struct Unserved {
    pub dir: tempfile::TempDir,
    pub root: PathBuf,
    pub repo: PathBuf,
}

impl Unserved {
    pub fn data(&self) -> PathBuf {
        self.root.join("data")
    }

    pub fn serve(self) -> Computer {
        let mut cfg = Config::new(self.data());
        cfg.port = 0;
        cfg.codex_home = Some(self.root.join("codex"));
        cfg.upstream_api = "http://127.0.0.1:9/v1".to_string();
        cfg.team = fast();
        let daemon = Daemon::open(cfg).unwrap();
        let serving = serve_here(&daemon).unwrap();
        let addr = serving.address;
        let config = ureq::Agent::config_builder().http_status_as_error(false);
        let config = config.timeout_global(Some(Duration::from_secs(60))).build();
        Computer {
            data: self.data(),
            _dir: self.dir,
            root: self.root,
            repo: self.repo,
            daemon,
            serving,
            base: format!("http://{addr}/argus/api/"),
            agent: ureq::Agent::new_with_config(config),
        }
    }
}

/// End a computer's daemon and give back the folder it lived in.
pub fn close(mut computer: Computer) -> tempfile::TempDir {
    computer.daemon.end_runs();
    computer.serving.end();
    let dir = std::mem::replace(&mut computer._dir, tempfile::tempdir().unwrap());
    // The database is let go when nothing holds the daemon any more.
    let daemon = computer.daemon.clone();
    drop(computer);
    let deadline = Instant::now() + Duration::from_secs(20);
    while Arc::strong_count(&daemon) > 1 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(Arc::strong_count(&daemon), 1, "something still holds the daemon");
    drop(daemon);
    dir
}

/// The same computer with a new daemon on the same folders, as after an update of Argus.
pub fn started_again(computer: Computer) -> Computer {
    let (root, repo) = (computer.root.clone(), computer.repo.clone());
    let dir = close(computer);
    Unserved { dir, root, repo }.serve()
}

/// What `look` finds, asked again until it finds something. On a busy Mac a turn with a commit
/// and a pull request takes more than half a minute.
#[track_caller]
pub fn until<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(90);
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(Instant::now() < deadline, "waited 90 s in vain: {what}");
        std::thread::sleep(Duration::from_millis(25));
    }
}

/// The member of a workspace as one computer shows it.
pub fn member(workspace: &Value, id: &str) -> Value {
    let mut members = workspace["members"].as_array().unwrap().iter();
    members.find(|m| m["id"] == id).cloned().unwrap_or(Value::Null)
}

/// Bat's computer makes a workspace for its project, Saraa's computer joins it with a
/// clone, and both see the other online. Gives both and the workspace's id.
pub fn two_in_a_workspace(role: &str) -> (Computer, Computer, String) {
    joined(Computer::new(None), "Mac of Bat", role)
}

/// The same with a computer that is there, whose user is called `bat_is`.
pub fn joined(bat: Computer, bat_is: &str, role: &str) -> (Computer, Computer, String) {
    let saraa = Computer::new(Some(&bat.repo));
    let id = join(&bat, &saraa, bat_is, role, &saraa.project());
    (bat, saraa, id)
}

/// Saraa's computer joins without a project: it has no repository of the workspace.
pub fn joined_without_code(bat: &Computer, saraa: &Computer) -> String {
    join(bat, saraa, "Mac of Bat", "participant", "")
}

fn join(bat: &Computer, saraa: &Computer, bat_is: &str, role: &str, project: &str) -> String {
    bat.link_on(bat_is);
    saraa.link_on("Mac of Saraa");

    let made = bat.post(
        "team/workspaces",
        json!({ "project_id": bat.project(), "name": "cart-demo" }),
    );
    let id = made["workspace"]["id"].as_str().unwrap().to_string();
    assert_eq!(
        (&made["workspace"]["role"], &made["workspace"]["invite"]),
        (&json!("admin"), &Value::Null)
    );
    let space = format!("team/workspaces/{id}");

    let invite = bat.post(&format!("{space}/invite"), json!({}));
    let (link, code) = (invite["link"].as_str().unwrap(), invite["code"].as_str().unwrap());
    assert!(link.starts_with("argus-team:") && code.len() == 6, "{invite}");
    // The code is in no answer that is only read.
    for read in [bat.get("team"), bat.get(&space)] {
        assert!(!read.to_string().contains(code), "{read}");
    }
    assert_eq!(bat.get(&space)["invite"]["open"], true);

    let asked = saraa.post(
        "team/join",
        json!({ "link": link, "code": code, "name": "Saraa", "project_id": project }),
    );
    assert_eq!(asked["join"]["state"], "waiting", "{asked}");
    // Nobody is a member before the admin's click.
    let request = until("the request reaches the admin", || {
        bat.get("team")["joins"].as_array().unwrap().first().cloned()
    });
    assert_eq!(
        (&request["name"], &request["workspace"], request["fingerprint"].as_str()),
        (&json!("Saraa"), &json!(id), Some(saraa.me().as_str())),
        "{request}"
    );
    assert_eq!(bat.get(&space)["members"].as_array().unwrap().len(), 1);
    assert_eq!(saraa.get("team")["workspaces"], json!([]));
    let join = format!("team/joins/{}", request["id"].as_str().unwrap());
    assert_eq!(
        bat.post(&join, json!({ "admit": true, "role": role })),
        json!({ "ok": true })
    );

    until("the joiner has the workspace", || {
        let team = saraa.get("team");
        let joining = team["joining"].as_array().unwrap();
        assert!(joining.iter().all(|j| j["state"] != "failed"), "{team}");
        (team["workspaces"][0]["id"] == id.as_str()).then_some(())
    });
    until("both see the other online", || {
        let theirs = member(&bat.get(&space), &saraa.me());
        let ours = member(&saraa.get(&space), &bat.me());
        (theirs["state"] == "online" && ours["state"] == "online").then_some(())
    });
    id
}
