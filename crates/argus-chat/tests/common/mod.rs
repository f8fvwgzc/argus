//! A host with a temporary folder and a stand-in for `codex app-server`.

// Each test file uses its own part of this.
#![allow(dead_code)]

use argus_chat::{Chats, Host};
use argus_projects::{Call, ProjectInfo};
use serde_json::{json, Value};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const CODEX: &str = include_str!("codex.sh");

pub struct TestHost {
    /// The files of the stand-in.
    pub codex: PathBuf,
    pub data: PathBuf,
    pub installed: Mutex<bool>,
    pub options: Mutex<Vec<(String, Value)>>,
    pub projects: Mutex<Vec<ProjectInfo>>,
    pub elsewhere: Mutex<Option<String>>,
    pub prepared: Mutex<Vec<PathBuf>>,
}

impl Host for TestHost {
    fn projects(&self) -> Vec<ProjectInfo> {
        self.projects.lock().unwrap().clone()
    }

    fn data_dir(&self) -> PathBuf {
        self.data.clone()
    }

    fn codex_home(&self) -> PathBuf {
        self.codex.join("home")
    }

    fn codex(&self) -> Option<PathBuf> {
        self.installed.lock().unwrap().then(|| self.codex.join("codex"))
    }

    fn codex_options(&self) -> Vec<(String, Value)> {
        self.options.lock().unwrap().clone()
    }

    fn codex_elsewhere(&self) -> Option<String> {
        self.elsewhere.lock().unwrap().clone()
    }

    fn mcp_url(&self) -> Option<String> {
        Some("http://127.0.0.1:1/mcp".to_string())
    }

    fn prepare(&self, root: &Path) {
        self.prepared.lock().unwrap().push(root.to_path_buf());
    }
}

pub struct Test {
    pub chats: Chats,
    pub host: Arc<TestHost>,
    /// The folder the chats work in.
    pub dir: PathBuf,
    _temp: tempfile::TempDir,
}

/// Write a program. Another process does it: a file that this one has open for
/// writing while another test starts a program could not be run.
fn write_program(at: &Path, text: &str) {
    let mut sh = Command::new("sh")
        .args(["-c", "cat > \"$1\" && chmod +x \"$1\"", "sh"])
        .arg(at)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    sh.stdin.take().unwrap().write_all(text.as_bytes()).unwrap();
    assert!(sh.wait().unwrap().success());
}

impl Test {
    pub fn new() -> Test {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let (codex, data, dir) = (root.join("codex"), root.join("data"), root.join("my app"));
        for folder in [&codex, &codex.join("home"), &data, &dir] {
            std::fs::create_dir(folder).unwrap();
        }
        write_program(&codex.join("codex"), CODEX);
        let host = TestHost {
            codex,
            data,
            installed: Mutex::new(true),
            options: Mutex::default(),
            projects: Mutex::default(),
            elsewhere: Mutex::default(),
            prepared: Mutex::default(),
        };
        let test = Test {
            chats: Chats::new(),
            host: Arc::new(host),
            dir,
            _temp: temp,
        };
        test.write("version", "0.160.0");
        test.settings(json!({ "model": "gpt-6.2-sol", "model_reasoning_effort": "high" }));
        test
    }

    /// Set Codex's settings, of a user who trusts the folder of the chats.
    pub fn settings(&self, mut settings: Value) {
        settings["projects"][self.dir.to_str().unwrap()]["trust_level"] = json!("trusted");
        self.write("config", &settings.to_string());
    }

    /// Set a file of the stand-in.
    pub fn write(&self, name: &str, text: &str) {
        std::fs::write(self.host.codex.join(name), text).unwrap();
    }

    pub fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.host.codex.join(name)).unwrap_or_default()
    }

    /// What was asked of the server with `method`, in order.
    pub fn heard(&self, method: &str) -> Vec<Value> {
        let lines = self.read("heard");
        let asked = lines.lines().map(|line| serde_json::from_str::<Value>(line).unwrap());
        asked
            .filter(|asked| asked["method"] == method)
            .map(|mut asked| asked["params"].take())
            .collect()
    }

    /// Put another file in the place of Codex, as an update does.
    pub fn install_again(&self) {
        let program = self.host.codex.join("codex");
        std::fs::copy(&program, program.with_extension("new")).unwrap();
        std::fs::rename(program.with_extension("new"), &program).unwrap();
    }

    /// Put a program in the place of Codex that does `first` and starts it, as Volta does. It
    /// counts in `versions` how often it was asked for the version.
    pub fn behind_a_starter(&self, first: &str) {
        let (program, real) = (self.host.codex.join("codex"), self.host.codex.join("real"));
        if real.exists() {
            std::fs::remove_file(&program).unwrap();
        } else {
            std::fs::rename(&program, &real).unwrap();
        }
        let starter = self.dir.with_file_name("starter");
        let counts = format!(
            "[ \"$1\" = --version ] && echo asked >> '{}/versions'",
            self.host.codex.display()
        );
        write_program(
            &starter,
            &format!("#!/bin/sh\n{counts}\n{first}\nexec '{}' \"$@\"\n", real.display()),
        );
        std::os::unix::fs::symlink(starter, program).unwrap();
    }

    /// How often the server was started.
    pub fn starts(&self) -> usize {
        self.read("started").lines().filter(|line| *line == "start").count()
    }

    pub fn try_call(&self, method: &str, path: &str, body: Value) -> Result<Value, String> {
        let (path, query) = path.split_once('?').unwrap_or((path, ""));
        let call = Call {
            method,
            path,
            query,
            body: &body,
            local: true,
        };
        let host: Arc<dyn Host> = self.host.clone();
        self.chats.handle(&host, &call).map_err(|e| format!("{e:#}"))
    }

    pub fn get(&self, path: &str) -> Value {
        self.try_call("GET", path, Value::Null).unwrap()
    }

    pub fn post(&self, path: &str, body: Value) -> Value {
        self.try_call("POST", path, body).unwrap()
    }

    pub fn refused(&self, path: &str, body: Value) -> String {
        self.try_call("POST", path, body).unwrap_err()
    }

    /// Start a chat in the folder; its id.
    pub fn start(&self, text: &str) -> String {
        let thread = self.post("chat", json!({ "folder": self.dir, "text": text }));
        thread["id"].as_str().unwrap().to_string()
    }

    /// Look at the chat until `until` is true of it.
    pub fn until(&self, id: &str, until: impl Fn(&Value) -> bool) -> Value {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let chat = self.get(&format!("chat/{id}"));
            if until(&chat) {
                return chat;
            }
            assert!(Instant::now() < end, "{chat:#}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn state(&self, id: &str, state: &str) -> Value {
        self.until(id, |chat| chat["thread"]["state"] == state)
    }

    /// Look at the page until `until` is true of it.
    pub fn page(&self, until: impl Fn(&Value) -> bool) -> Value {
        let end = Instant::now() + Duration::from_secs(10);
        loop {
            let page = self.get("chat");
            if until(&page) {
                return page;
            }
            assert!(Instant::now() < end, "{page:#}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

/// The rows of a chat: kind, and what they say.
pub fn rows(chat: &Value) -> Vec<(String, String)> {
    let rows = chat["items"].as_array().unwrap().iter();
    let text = |value: &Value| value.as_str().unwrap_or("").to_string();
    rows.map(|row| {
        let said = [&row["text"], &row["args"]].map(text).concat();
        (text(&row["kind"]), said)
    })
    .collect()
}

pub fn is_alive(pid: &str) -> bool {
    let probe = Command::new("kill").args(["-0", pid]).stderr(Stdio::null()).status();
    probe.unwrap().success()
}
