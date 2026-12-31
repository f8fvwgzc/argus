//! The real `argus serve` on SIGTERM and SIGINT: no Codex run of the issue board outlives it.

#![cfg(unix)]

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

/// Writes down its process id and the one of its command, which like Codex' commands runs in a
/// process group of its own. Both go on until they are killed, whatever else they are asked.
/// What the daemon asks to see whether Codex is ready is answered at once.
const CODEX: &str = r#"#!/bin/sh
case "$1" in
  --version) echo "codex-cli 1.0.0"; exit ;;
  login) echo "Logged in using ChatGPT"; exit ;;
esac
here=$(cd "$(dirname "$0")" && pwd)
cat > /dev/null
trap 'echo INT >> "$here/signals"' INT
trap '' TERM
echo '{"type":"thread.started","thread_id":"thread-1"}'
echo '{"type":"turn.started"}'
set -m
sh -c 'trap "" TERM; echo $$ > "$0/inner"; while :; do sleep 0.1; done' "$here" &
set +m
echo $$ > "$here/outer"
while :; do sleep 0.1; done
"#;

struct Served {
    daemon: Child,
    /// `http://127.0.0.1:<port>/argus/api/`
    api: String,
    bin: PathBuf,
    project: String,
    agent: ureq::Agent,
    _dir: tempfile::TempDir,
}

/// A failed test must leave nothing running.
impl Drop for Served {
    fn drop(&mut self) {
        let _ = self.daemon.kill();
        let _ = self.daemon.wait();
        for name in ["outer", "inner"] {
            if let Some(pid) = pid(&self.bin.join(name)).filter(|p| alive(*p)) {
                // SAFETY: kill only sends a signal, here to a process this test started.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }
}

fn pid(file: &Path) -> Option<i32> {
    let text = std::fs::read_to_string(file).ok()?;
    text.strip_suffix('\n')?.parse().ok()
}

fn alive(pid: i32) -> bool {
    let out = Command::new("ps")
        .args(["-o", "stat=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    let state = String::from_utf8_lossy(&out.stdout).trim().to_string();
    !state.is_empty() && !state.starts_with('Z')
}

fn until<T>(what: &str, mut check: impl FnMut() -> Option<T>) -> T {
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        if let Some(found) = check() {
            return found;
        }
        assert!(Instant::now() < deadline, "waited too long until {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// `argus serve` on a free port, with everything it could touch in a temporary folder.
fn serve() -> Served {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (bin, day) = (root.join("bin"), root.join("codex/sessions/2026/01/01"));
    for folder in [&bin, &day, &root.join("home"), &root.join("notes")] {
        std::fs::create_dir_all(folder).unwrap();
    }
    let meta = json!({
        "timestamp": "2026-01-01T00:00:00.000Z", "type": "session_meta",
        "payload": { "id": "thread-0", "timestamp": "2026-01-01T00:00:00.000Z",
                     "cwd": root.join("notes"), "originator": "codex_cli_rs", "source": "cli" }
    });
    let rollout = "rollout-2026-01-01T00-00-00-00000000-0000-0000-0000-000000000001.jsonl";
    std::fs::write(day.join(rollout), format!("{meta}\n")).unwrap();
    // Written by another process: Linux refuses to run a file this one may still hold open in a
    // child it forks meanwhile.
    let codex = bin.join("codex");
    let mut sh = Command::new("sh")
        .args(["-c", "cat > \"$1\" && chmod +x \"$1\"", "sh"])
        .arg(&codex)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    sh.stdin.take().unwrap().write_all(CODEX.as_bytes()).unwrap();
    assert!(sh.wait().unwrap().success());

    let path = std::env::var_os("PATH").unwrap();
    let dirs = std::iter::once(bin.clone()).chain(std::env::split_paths(&path));
    let mut command = Command::new(env!("CARGO_BIN_EXE_argus"));
    for (name, _) in std::env::vars_os() {
        let name = name.to_string_lossy().into_owned();
        if ["ARGUS_", "LGE_", "CODEX_"].iter().any(|p| name.starts_with(p)) {
            command.env_remove(name);
        }
    }
    command
        .args(["serve", "--host", "127.0.0.1", "--port", "0", "--data-dir"])
        .arg(root.join("data"))
        .arg("--codex-home")
        .arg(root.join("codex"))
        .current_dir(&root)
        .env("HOME", root.join("home"))
        .env("CODEX_HOME", root.join("codex"))
        .env("PATH", std::env::join_paths(dirs).unwrap())
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    // SAFETY: `signal` may be called between fork and exec. A test run in the background of a
    // script has SIGINT ignored, and the daemon would keep it so.
    unsafe {
        command.pre_exec(|| {
            libc::signal(libc::SIGINT, libc::SIG_DFL);
            Ok(())
        })
    };
    let mut daemon = command.spawn().unwrap();
    let mut log = BufReader::new(daemon.stderr.take().unwrap()).lines();
    let address = loop {
        let line = log.next().expect("the daemon says where it listens").unwrap();
        if let Some((_, rest)) = line.split_once("proxy and page on ") {
            break rest.split_whitespace().next().unwrap().to_string();
        }
    };
    // Read on: a daemon must not fail to write its log.
    std::thread::spawn(move || log.for_each(drop));

    let mut served = Served {
        daemon,
        api: format!("{address}/argus/api/"),
        bin,
        project: String::new(),
        agent: ureq::Agent::new_with_config(ureq::Agent::config_builder().proxy(None).build()),
        _dir: dir,
    };
    served.project = served.get("projects")["projects"][0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let found = served.get("board")["codex"]["path"].clone();
    assert_eq!(found, json!(codex), "never the real Codex");
    served
}

impl Served {
    fn get(&self, path: &str) -> Value {
        let mut answer = self.agent.get(format!("{}{path}", self.api)).call().unwrap();
        serde_json::from_str(&answer.body_mut().read_to_string().unwrap()).unwrap()
    }

    fn post(&self, path: &str, body: Value) -> Value {
        let request = self.agent.post(format!("{}{path}", self.api));
        let request = request.header("Content-Type", "application/json");
        let mut answer = request.send(body.to_string()).unwrap();
        serde_json::from_str(&answer.body_mut().read_to_string().unwrap()).unwrap()
    }

    /// Start a run; the process ids of Codex and of its command.
    fn run(&self) -> [i32; 2] {
        let issue = self.post(
            "board/issues",
            json!({ "project_id": self.project, "title": "Endless" }),
        );
        let path = format!("board/issues/{}/run", issue["id"].as_str().unwrap());
        self.post(&path, json!({ "mode": "discuss", "message": "x" }));
        let pids = ["outer", "inner"].map(|name| until("Codex runs", || pid(&self.bin.join(name))));
        assert!(pids.iter().all(|p| alive(*p)));
        pids
    }

    /// Send `signal` to the daemon; how it ended and how long that took.
    fn end(&mut self, signal: i32) -> (ExitStatus, Duration) {
        let began = Instant::now();
        let daemon = i32::try_from(self.daemon.id()).unwrap();
        // SAFETY: kill only sends a signal, here to the daemon this test started.
        assert_eq!(unsafe { libc::kill(daemon, signal) }, 0);
        let status = until("the daemon ends", || self.daemon.try_wait().unwrap());
        (status, began.elapsed())
    }
}

#[test]
fn a_codex_run_ends_with_the_daemon() {
    for signal in [libc::SIGTERM, libc::SIGINT] {
        let mut served = serve();
        let pids = served.run();
        let (status, took) = served.end(signal);
        eprintln!("signal {signal}: ended after {took:?}");
        let left: Vec<i32> = pids.into_iter().filter(|p| alive(*p)).collect();
        assert!(left.is_empty(), "still running after signal {signal}: {left:?}");
        assert_eq!(status.signal(), Some(signal), "it ends by the signal: {status}");
        assert!(took < Duration::from_secs(5), "launchd waits no longer: {took:?}");
        let seen = std::fs::read_to_string(served.bin.join("signals")).unwrap();
        assert_eq!(seen, "INT\n", "Codex was interrupted first");
    }
}

#[test]
fn a_daemon_without_runs_ends_at_once() {
    let mut served = serve();
    let (status, took) = served.end(libc::SIGTERM);
    assert_eq!(status.signal(), Some(libc::SIGTERM), "{status}");
    assert!(took < Duration::from_millis(500), "{took:?}");
}

/// Look at the open sockets of the programs that `parent` starts, again and again, as `lsof` and
/// some guards of a company's computers do.
#[cfg(target_os = "macos")]
fn look_at_children(parent: i32, until: Instant) {
    // `struct socket_fdinfo` of <sys/proc_info.h> and more.
    const ROOM: usize = 4096;
    const PROC_PIDFDSOCKETINFO: i32 = 3;
    const PROX_FDTYPE_SOCKET: u32 = 2;
    let (mut children, mut about) = ([0i32; 64], [0u64; ROOM / 8]);
    // SAFETY: every call writes at most as many bytes as it is told, to arrays that are live.
    unsafe {
        while Instant::now() < until {
            let count = libc::proc_listchildpids(parent, children.as_mut_ptr().cast(), size_of_val(&children) as i32);
            for child in children.iter().take(usize::try_from(count).unwrap_or(0)) {
                let mut files: [libc::proc_fdinfo; 128] = std::mem::zeroed();
                let size = size_of_val(&files) as i32;
                let got = libc::proc_pidinfo(*child, libc::PROC_PIDLISTFDS, 0, files.as_mut_ptr().cast(), size);
                let got = usize::try_from(got).unwrap_or(0) / size_of::<libc::proc_fdinfo>();
                for file in files.iter().take(got).filter(|f| f.proc_fdtype == PROX_FDTYPE_SOCKET) {
                    let room = about.as_mut_ptr().cast();
                    libc::proc_pidfdinfo(*child, file.proc_fd, PROC_PIDFDSOCKETINFO, room, ROOM as i32);
                }
            }
        }
    }
}

/// macOS takes the sockets of a program when somebody looks at a child of it that is just being
/// started. The daemon answered nobody any more after that, and SIGTERM did not end it.
#[cfg(target_os = "macos")]
#[test]
fn a_program_that_looks_at_its_children_does_not_harm_the_daemon() {
    let mut served = serve();
    let daemon = i32::try_from(served.daemon.id()).unwrap();
    let until = Instant::now() + Duration::from_secs(3);
    std::thread::scope(|s| {
        for _ in 0..3 {
            s.spawn(|| look_at_children(daemon, until));
        }
        // Each of these has the daemon start programs. An answer can be lost, not the daemon.
        let folder = served.bin.parent().unwrap().join("notes");
        while Instant::now() < until {
            let request = served.agent.post(format!("{}projects", served.api));
            let request = request.header("Content-Type", "application/json");
            let _ = request.send(json!({ "root": folder, "name": "notes" }).to_string());
        }
    });
    // More than the times it tries again within a minute.
    for _ in 0..30 {
        served.get("status");
        // A connection of its own each time.
        served.agent = ureq::Agent::new_with_config(ureq::Agent::config_builder().proxy(None).build());
    }
    assert!(served.daemon.try_wait().unwrap().is_none(), "it goes on");
    let (status, _) = served.end(libc::SIGTERM);
    assert_eq!(status.signal(), Some(libc::SIGTERM), "{status}");
}
