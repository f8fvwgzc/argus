//! Codex's server as a child process: `codex app-server`, one JSON object per
//! line in both directions. Every request has a time limit of its own, and no
//! lock is held while one waits.

use crate::lock;
use argus_core::family::{Ending, CLOSING};
use argus_core::process::own_group;
use argus_core::terminal::{self, Variables};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::fmt;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// Longest line read. The turns of a chat come as one line, with the output of
/// every command in them.
const LINE_MAX: usize = 64 * 1024 * 1024;
/// How much of what it writes to its errors is kept, in bytes.
const ERRORS_KEPT: usize = 8 * 1024;
/// How often an ending is looked at, and whether an answer is still wanted.
const END_STEP: Duration = Duration::from_millis(10);
const LOOK: Duration = Duration::from_millis(50);
/// After this long without an answer the server is asked whether it is there at all,
/// up to so many times. A living one says no to a second `initialize` at once, before
/// it looks at any thread: no turn, summary or slow MCP server holds that up. The time
/// that a Mac sleeps does not count.
const HELLO: Duration = Duration::from_secs(8);
const HELLOS: usize = 3;

/// Keys that the daemon may have in its environment for itself. Codex has a
/// sign-in of its own, and its commands must not see them. One that the user's
/// terminal has set Codex gets there too.
const KEYS: [&str; 3] = ["CODEX_API_KEY", "OPENAI_API_KEY", "ANTHROPIC_API_KEY"];

/// Who hears what Codex's server says by itself. Both are called from the thread
/// that reads its output, in the order of its lines, so neither may wait for an
/// answer of the server.
pub(crate) trait Listener: Send + Sync + 'static {
    /// Something happened.
    fn said(&self, method: &str, params: &Value);
    /// It asks something, and waits until [`Server::answer`] or [`Server::refuse`]
    /// is called with `id`.
    fn asked(&self, server: &Arc<Server>, id: Value, method: &str, params: &Value);
    /// It is gone, and with it every thread it had open.
    fn ended(&self, server: &Arc<Server>);
}

/// What Codex's server is started from.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Start {
    pub program: PathBuf,
    /// Codex's home folder; `None` leaves it to Codex.
    pub home: Option<PathBuf>,
    /// Where it runs: a folder that is not a project.
    pub dir: PathBuf,
    /// Settings that go before those in Codex's own files.
    pub options: Vec<(String, Value)>,
    /// The variable with the key of its model provider.
    pub key: Option<String>,
}

impl Start {
    fn command(&self, terminal: Option<&Variables>) -> Command {
        let mut command = Command::new(&self.program);
        // First, as it removes variables set below.
        terminal::start_in(terminal, &mut command, &self.program);
        command.arg("app-server");
        for (key, value) in &self.options {
            // A JSON string or number is written the same way in TOML.
            command.arg("-c").arg(format!("{key}={value}"));
        }
        match &self.home {
            Some(home) => command.env("CODEX_HOME", home),
            None => command.env_remove("CODEX_HOME"),
        };
        for key in KEYS.into_iter().filter(|key| self.key.as_deref() != Some(*key)) {
            let there = terminal.and_then(|all| all.iter().find(|one| one.0 == key));
            if there.is_none_or(|(_, value)| std::env::var_os(key).as_ref() == Some(value)) {
                command.env_remove(key);
            }
        }
        command
            .current_dir(&self.dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        own_group(&mut command);
        command
    }
}

/// Why a request has no result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Failure {
    /// Codex said no, in its own words.
    Refused(String),
    /// No answer within the time limit.
    Late,
    /// The server is gone.
    Gone,
}

impl Failure {
    /// Whether Codex said no with these words in it.
    pub(crate) fn says(&self, words: &str) -> bool {
        matches!(self, Failure::Refused(text) if text.contains(words))
    }
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Failure::Refused(text) => write!(f, "Codex said: {text}"),
            Failure::Late => f.write_str("Codex did not answer in time. Try again."),
            Failure::Gone => f.write_str("Codex ended before it answered. Try again."),
        }
    }
}

impl std::error::Error for Failure {}

/// The requests that wait for an answer, by id.
#[derive(Default)]
struct Waiting {
    last: u64,
    asked: HashMap<u64, Sender<Result<Value, Failure>>>,
    /// No answer will come any more.
    over: bool,
}

struct Process {
    child: Child,
    /// Reaped: its process id may be another program's by now.
    over: bool,
}

/// A running `codex app-server`.
pub(crate) struct Server {
    process: Mutex<Process>,
    /// To the thread that writes its input. A server that does not read must not
    /// hold up the caller; `None` closes the input.
    input: Mutex<Option<Sender<String>>>,
    waiting: Mutex<Waiting>,
    errors: Arc<Mutex<Vec<u8>>>,
    /// Counts the lines it has written.
    lines: AtomicU64,
    /// It is being asked whether it is there.
    doubted: AtomicBool,
    /// It was not, and was ended for that.
    hung: AtomicBool,
    me: Weak<Server>,
}

impl Server {
    /// Start it, with the variables of the user's terminal where this process
    /// does not have them. It answers nothing but `initialize` at first.
    pub(crate) fn start(
        start: &Start,
        terminal: Option<&Variables>,
        listener: Arc<dyn Listener>,
    ) -> std::io::Result<Arc<Server>> {
        let mut child = argus_core::process::spawn(&mut start.command(terminal))?;
        let (stdin, stdout, stderr) = (child.stdin.take(), child.stdout.take(), child.stderr.take());
        let (input, lines) = channel();
        let server = Arc::new_cyclic(|me| Server {
            process: Mutex::new(Process { child, over: false }),
            input: Mutex::new(Some(input)),
            waiting: Mutex::default(),
            errors: Arc::default(),
            lines: AtomicU64::new(0),
            doubted: AtomicBool::new(false),
            hung: AtomicBool::new(false),
            me: me.clone(),
        });
        if let Some(stdin) = stdin {
            std::thread::spawn(move || write_lines(stdin, &lines));
        }
        if let Some(stderr) = stderr {
            let errors = server.errors.clone();
            std::thread::spawn(move || keep_tail(stderr, &errors));
        }
        let reader = server.clone();
        std::thread::spawn(move || {
            if let Some(stdout) = stdout {
                each_line(BufReader::new(stdout), LINE_MAX, |line| reader.hear(line, &*listener));
            }
            reader.end();
            listener.ended(&reader);
        });
        Ok(server)
    }

    /// Ask it for something and wait for the answer, `limit` at most.
    pub(crate) fn ask(&self, method: &str, params: Value, limit: Duration) -> Result<Value, Failure> {
        self.ask_while(method, params, limit, &|| true)
    }

    /// The same, but only as long as `wanted` says so.
    pub(crate) fn ask_while(
        &self,
        method: &str,
        params: Value,
        limit: Duration,
        wanted: &dyn Fn() -> bool,
    ) -> Result<Value, Failure> {
        let (tell, answer) = channel();
        let id = {
            let mut waiting = lock(&self.waiting);
            if waiting.over {
                return Err(Failure::Gone);
            }
            waiting.last += 1;
            let id = waiting.last;
            waiting.asked.insert(id, tell);
            id
        };
        self.write(&json!({ "id": id, "method": method, "params": params }));
        let until = Instant::now() + limit;
        let mut doubt = until.min(Instant::now() + HELLO);
        loop {
            // The first `initialize` can take minutes, a later one is this question.
            if method != "initialize" && Instant::now() >= doubt {
                self.doubt();
                doubt = Instant::now() + HELLO;
            }
            let left = until.saturating_duration_since(Instant::now());
            match answer.recv_timeout(left.min(LOOK)) {
                Ok(answer) => return answer,
                Err(RecvTimeoutError::Disconnected) => return Err(Failure::Gone),
                Err(RecvTimeoutError::Timeout) if left.is_zero() || !wanted() => {
                    lock(&self.waiting).asked.remove(&id);
                    return Err(Failure::Late);
                }
                Err(RecvTimeoutError::Timeout) => {}
            }
        }
    }

    /// See whether it is there at all, beside the caller.
    fn doubt(&self) {
        let Some(server) = self.me.upgrade() else { return };
        if !server.doubted.swap(true, Ordering::SeqCst) {
            std::thread::spawn(move || {
                server.end_if_hung(HELLO);
                server.doubted.store(false, Ordering::SeqCst);
            });
        }
    }

    /// End it when it says nothing at all, `wait` after each time it was asked.
    pub(crate) fn end_if_hung(&self, wait: Duration) {
        let heard = self.lines.load(Ordering::SeqCst);
        let silent = || self.lines.load(Ordering::SeqCst) == heard;
        let hello = json!({ "clientInfo": { "name": "argus", "version": env!("CARGO_PKG_VERSION") } });
        for _ in 0..HELLOS {
            let answer = self.ask_while("initialize", hello.clone(), wait, &silent);
            if answer != Err(Failure::Late) || !silent() {
                return;
            }
        }
        self.hung.store(true, Ordering::SeqCst);
        self.end();
    }

    /// Whether it was ended because it said nothing any more.
    pub(crate) fn has_hung(&self) -> bool {
        self.hung.load(Ordering::SeqCst)
    }

    /// Tell it something it does not answer.
    pub(crate) fn tell(&self, method: &str) {
        self.write(&json!({ "method": method }));
    }

    /// Answer its question `id`.
    pub(crate) fn answer(&self, id: &Value, result: &Value) {
        self.write(&json!({ "id": id, "result": result }));
    }

    /// Say that its question `id` gets no answer. It goes on without.
    pub(crate) fn refuse(&self, id: &Value, message: &str) {
        self.write(&json!({ "id": id, "error": { "code": -32601, "message": message } }));
    }

    fn write(&self, message: &Value) {
        if let Some(input) = &*lock(&self.input) {
            let _ = input.send(format!("{message}\n"));
        }
    }

    fn hear(self: &Arc<Server>, line: Line, listener: &dyn Listener) {
        self.lines.fetch_add(1, Ordering::SeqCst);
        let line = match line {
            Line::Whole(line) => line,
            Line::Skipped(start) => {
                if let Some(id) = answered(&start) {
                    let why = Failure::Refused("the answer is too long".into());
                    self.resolve(id, Err(why));
                }
                return;
            }
        };
        let Ok(message) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let params = &message["params"];
        match (message.get("id"), message["method"].as_str()) {
            (Some(id), Some(method)) => listener.asked(self, id.clone(), method, params),
            (None, Some(method)) => listener.said(method, params),
            (Some(id), None) => {
                let answer = match message.get("error") {
                    Some(error) => Err(Failure::Refused(error_text(error))),
                    None => Ok(message["result"].clone()),
                };
                if let Some(id) = id.as_u64() {
                    self.resolve(id, answer);
                }
            }
            (None, None) => {}
        }
    }

    fn resolve(&self, id: u64, answer: Result<Value, Failure>) {
        let asked = lock(&self.waiting).asked.remove(&id);
        if let Some(tell) = asked {
            let _ = tell.send(answer);
        }
    }

    pub(crate) fn is_gone(&self) -> bool {
        lock(&self.waiting).over
    }

    /// The last line it wrote to its errors, without the colors.
    pub(crate) fn last_error(&self) -> String {
        let errors = lock(&self.errors).clone();
        let text = String::from_utf8_lossy(&errors).into_owned();
        let last = text.lines().map(plain).rfind(|line| !line.trim().is_empty());
        last.unwrap_or_default().trim().to_string()
    }

    /// Close its input, and wait until nothing of it is left. Codex then ends its
    /// turns with what they started, and lets go of its threads. When it does not,
    /// harder steps follow, within 4 s.
    pub(crate) fn end(&self) {
        let mut process = lock(&self.process);
        if !process.over {
            let mut ending = Ending::of(&process.child, CLOSING);
            lock(&self.input).take();
            while !ending.is_over(&mut process.child) {
                std::thread::sleep(END_STEP);
            }
            let _ = process.child.wait();
            process.over = true;
        }
        let mut waiting = lock(&self.waiting);
        waiting.over = true;
        waiting.asked.clear();
    }

    /// End it, but wait no longer than `limit`.
    pub(crate) fn end_within(self: &Arc<Server>, limit: Duration) {
        let (done, over) = channel();
        let server = self.clone();
        std::thread::spawn(move || {
            server.end();
            let _ = done.send(());
        });
        let _ = over.recv_timeout(limit);
    }
}

/// The words of an error in Codex's answer.
fn error_text(error: &Value) -> String {
    match error["message"].as_str().map(str::trim) {
        Some(text) if !text.is_empty() => text.to_string(),
        _ => "an error without a message".to_string(),
    }
}

/// The request a line that was not kept is the answer to.
fn answered(start: &[u8]) -> Option<u64> {
    let digits = start.strip_prefix(b"{\"id\":")?;
    let end = digits.iter().position(|b| !b.is_ascii_digit())?;
    std::str::from_utf8(&digits[..end]).ok()?.parse().ok()
}

fn write_lines(mut input: impl Write, lines: &Receiver<String>) {
    for line in lines {
        if input.write_all(line.as_bytes()).and_then(|()| input.flush()).is_err() {
            return;
        }
    }
}

/// Keep the end of what `from` says, until it ends.
fn keep_tail(mut from: impl Read, kept: &Mutex<Vec<u8>>) {
    let mut chunk = [0; 4096];
    loop {
        match from.read(&mut chunk) {
            Ok(0) => return,
            Ok(n) => {
                let mut kept = lock(kept);
                kept.extend_from_slice(&chunk[..n]);
                let extra = kept.len().saturating_sub(ERRORS_KEPT);
                kept.drain(..extra);
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(_) => return,
        }
    }
}

/// `text` without the escape sequences of a terminal.
fn plain(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            // `ESC [ … m`: up to its first letter.
            let _ = chars.by_ref().find(|c| c.is_ascii_alphabetic());
        } else {
            plain.push(c);
        }
    }
    plain
}

enum Line<'a> {
    Whole(&'a [u8]),
    /// Longer than allowed: how it began.
    Skipped(Vec<u8>),
}

/// Call `each` with every line of `from` until it ends. Of a line longer than
/// `max` only the start is kept, so memory stays bounded.
fn each_line(mut from: impl BufRead, max: usize, mut each: impl FnMut(Line)) {
    const START: u64 = 40;
    let mut line = Vec::new();
    loop {
        line.clear();
        let read = from.by_ref().take(max as u64).read_until(b'\n', &mut line);
        match read {
            Ok(0) | Err(_) => return,
            Ok(n) if n < max || line.ends_with(b"\n") => each(Line::Whole(&line)),
            Ok(_) => {
                line.truncate(START as usize);
                let start = std::mem::take(&mut line);
                if skip_line(&mut from).is_err() {
                    return;
                }
                each(Line::Skipped(start));
            }
        }
    }
}

/// Read past the end of the line.
fn skip_line(from: &mut impl BufRead) -> std::io::Result<()> {
    loop {
        let chunk = match from.fill_buf() {
            Ok(chunk) => chunk,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        let end = chunk.iter().position(|b| *b == b'\n');
        let used = end.map_or(chunk.len(), |i| i + 1);
        from.consume(used);
        if end.is_some() || used == 0 {
            return Ok(());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;
    use std::path::Path;

    /// A listener that keeps what it heard.
    #[derive(Default)]
    struct Heard {
        said: Mutex<Vec<String>>,
        ended: Mutex<bool>,
    }

    impl Listener for Heard {
        fn said(&self, method: &str, params: &Value) {
            lock(&self.said).push(format!("{method} {params}"));
        }

        fn asked(&self, server: &Arc<Server>, id: Value, method: &str, _: &Value) {
            lock(&self.said).push(format!("asked {method}"));
            if method == "known" {
                server.answer(&id, &json!({ "decision": "yes" }));
            } else {
                server.refuse(&id, "no");
            }
        }

        fn ended(&self, _: &Arc<Server>) {
            *lock(&self.ended) = true;
        }
    }

    /// A program with `body` in `dir`, started as Codex's server.
    fn started(dir: &Path, body: &str, options: Vec<(String, Value)>) -> (Arc<Server>, Arc<Heard>) {
        let program = dir.join("codex");
        // Written by another process: one of this one that forks at the wrong
        // moment would keep the file open, and it could not be started.
        let mut writer = Command::new("sh")
            .args(["-c", "cat > \"$1\" && chmod +x \"$1\"", "sh"])
            .arg(&program)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        writer
            .stdin
            .take()
            .unwrap()
            .write_all(format!("#!/bin/sh\n{body}").as_bytes())
            .unwrap();
        assert!(writer.wait().unwrap().success());
        let start = Start {
            program,
            home: Some(dir.to_path_buf()),
            dir: dir.to_path_buf(),
            options,
            key: None,
        };
        let heard = Arc::new(Heard::default());
        (Server::start(&start, None, heard.clone()).unwrap(), heard)
    }

    fn until(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while !done() {
            assert!(Instant::now() < deadline, "{what}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    const LONG: Duration = Duration::from_secs(20);

    #[test]
    fn requests_find_their_answers_and_bad_lines_are_skipped() {
        let dir = tempfile::tempdir().unwrap();
        // It answers the second request first.
        let body = r#"
            read -r one; read -r two
            echo 'not JSON'; printf '{"id":\377}\n'; echo '{"method":"thread/started","params":{"a":1}}'
            echo '{"id":2,"result":{"n":2}}'; echo '{"id":1,"error":{"code":-1,"message":" no such thread "}}'
            echo '{"id":77,"result":{}}'
            cat > /dev/null"#;
        let (server, heard) = started(dir.path(), body, Vec::new());
        std::thread::scope(|s| {
            let first = s.spawn(|| server.ask("first", json!({}), LONG));
            until("the first is asked", || lock(&server.waiting).last == 1);
            assert_eq!(server.ask("second", json!({}), LONG), Ok(json!({ "n": 2 })));
            let refused = first.join().unwrap().unwrap_err();
            assert!(refused.says("no such thread") && !refused.says("other"), "{refused:?}");
        });
        assert_eq!(*lock(&heard.said), [r#"thread/started {"a":1}"#]);
        assert!(lock(&server.waiting).asked.is_empty());
        server.end();
    }

    #[test]
    fn a_request_without_an_answer_ends_in_time_and_the_others_go_on() {
        let dir = tempfile::tempdir().unwrap();
        let body = r#"
            while read -r line; do case "$line" in *quick*) echo '{"id":2,"result":true}' ;; esac; done"#;
        let (server, _) = started(dir.path(), body, Vec::new());
        assert_eq!(
            server.ask("silent", json!({}), Duration::from_millis(50)),
            Err(Failure::Late)
        );
        assert_eq!(server.ask("quick", json!({}), LONG), Ok(json!(true)));
        server.end();
    }

    #[test]
    fn one_that_is_only_slow_goes_on_and_one_that_hangs_is_ended() {
        let dir = tempfile::tempdir().unwrap();
        let body = r#"
            while read -r line; do case "$line" in
              *initialize*) echo '{"method":"greeted"}' ;;
              *hang*) cat > /dev/null ;;
            esac; done"#;
        let (server, heard) = started(dir.path(), body, Vec::new());
        let short = Duration::from_millis(50);
        assert_eq!(server.ask("slow", json!({}), short), Err(Failure::Late));
        until("it is asked whether it is there", || !lock(&heard.said).is_empty());
        server.end_if_hung(LONG);
        assert!(!server.is_gone() && !server.has_hung());
        assert_eq!(server.ask("hang", json!({}), short), Err(Failure::Late));
        server.end_if_hung(short);
        assert!(server.is_gone() && server.has_hung());
        until("its end is heard", || *lock(&heard.ended));
    }

    #[test]
    fn its_questions_are_answered_with_their_own_id() {
        let dir = tempfile::tempdir().unwrap();
        let body = r#"
            echo '{"id":0,"method":"known","params":{}}'; read -r answer; echo "$answer" > known
            echo '{"id":"x-1","method":"strange","params":{}}'; read -r answer; echo "$answer" > strange
            cat > /dev/null"#;
        let (server, heard) = started(dir.path(), body, Vec::new());
        until("both were asked", || lock(&heard.said).len() == 2);
        let written = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap_or_default();
        until("both were answered", || written("strange").ends_with('\n'));
        assert_eq!(written("known"), "{\"id\":0,\"result\":{\"decision\":\"yes\"}}\n");
        assert!(
            written("strange").starts_with("{\"id\":\"x-1\",\"error\":"),
            "{}",
            written("strange")
        );
        server.end();
    }

    #[test]
    fn one_that_dies_leaves_nobody_waiting() {
        let dir = tempfile::tempdir().unwrap();
        let body = r#"read -r line; printf '\033[2mhalf\033[0m\n\033[31mERROR\033[0m out of luck\n\n' >&2; exit 3"#;
        let (server, heard) = started(dir.path(), body, Vec::new());
        assert_eq!(server.ask("anything", json!({}), LONG), Err(Failure::Gone));
        until("its end is heard", || *lock(&heard.ended));
        until("its errors are read", || server.last_error() == "ERROR out of luck");
        assert_eq!(server.ask("more", json!({}), LONG), Err(Failure::Gone));
        server.end();
    }

    #[test]
    fn its_end_takes_what_it_started_along() {
        let dir = tempfile::tempdir().unwrap();
        // A command in a group of its own, as Codex starts them, and a server that
        // does not end by itself.
        let body = r#"
            set -m; sleep 60 & echo $! > command; set +m
            echo '{"method":"ready"}'
            cat > /dev/null; echo closed > closed; sleep 60"#;
        let (server, heard) = started(dir.path(), body, Vec::new());
        until("it runs", || !lock(&heard.said).is_empty());
        let command = std::fs::read_to_string(dir.path().join("command")).unwrap();
        let lives = || {
            let ps = Command::new("ps").args(["-p", command.trim(), "-o", "stat="]).output();
            let state = String::from_utf8(ps.unwrap().stdout).unwrap();
            !state.trim().is_empty() && !state.starts_with('Z')
        };
        let ps = Command::new("ps").args(["-p", command.trim(), "-o", "pgid="]).output();
        let group = String::from_utf8(ps.unwrap().stdout).unwrap();
        assert_eq!(group.trim(), command.trim(), "a group of its own");
        assert!(lives());
        let began = Instant::now();
        server.end_within(Duration::from_millis(4_500));
        assert!(began.elapsed() < Duration::from_millis(4_500), "{:?}", began.elapsed());
        assert!(dir.path().join("closed").exists(), "its input was closed first");
        assert!(!lives());
        until("its end is heard", || *lock(&heard.ended));
    }

    #[test]
    fn it_gets_its_settings_and_none_of_the_keys() {
        let dir = tempfile::tempdir().unwrap();
        let body = r#"printf '%s\n' "$@" > args; echo "$CODEX_HOME" > home; pwd -P > cwd; cat > /dev/null"#;
        let options = vec![
            ("openai_base_url".to_string(), json!("http://127.0.0.1:1/v1")),
            ("thread_unload_delay_secs".to_string(), json!(0)),
        ];
        let (server, _) = started(dir.path(), body, options.clone());
        let written = |name: &str| std::fs::read_to_string(dir.path().join(name)).unwrap_or_default();
        until("it runs", || written("cwd").ends_with('\n'));
        server.end();
        let args = "app-server\n-c\nopenai_base_url=\"http://127.0.0.1:1/v1\"\n-c\nthread_unload_delay_secs=0\n";
        assert_eq!(written("args"), args);
        assert_eq!(written("home").trim(), dir.path().to_string_lossy());
        let mut start = Start {
            program: "/bin/codex".into(),
            home: None,
            dir: dir.path().into(),
            options,
            key: None,
        };
        let taken_out = |command: &Command, key: &str| command.get_envs().any(|one| one == (OsStr::new(key), None));
        let command = start.command(None);
        for key in ["CODEX_API_KEY", "OPENAI_API_KEY", "ANTHROPIC_API_KEY", "CODEX_HOME"] {
            assert!(taken_out(&command, key), "{key}");
        }
        // The one its model provider needs stays.
        start.key = Some("OPENAI_API_KEY".into());
        let command = start.command(None);
        assert!(!taken_out(&command, "OPENAI_API_KEY") && taken_out(&command, "CODEX_API_KEY"));
    }

    #[test]
    fn it_starts_as_in_the_users_terminal() {
        let dir = tempfile::tempdir().unwrap();
        let start = Start {
            program: "/opt/codex/bin/codex".into(),
            home: None,
            dir: dir.path().into(),
            options: Vec::new(),
            key: None,
        };
        let there = [
            ("PATH", "/opt/tools:/usr/bin"),
            ("COMPANY_KEY", "k"),
            ("OPENAI_API_KEY", "of the terminal"),
            ("CODEX_HOME", "/elsewhere"),
        ];
        let there: Variables = there.map(|(name, value)| (name.into(), value.into())).into();
        let mut given: Vec<_> = Vec::new();
        for (name, value) in start.command(Some(&there)).get_envs() {
            given.extend(value.map(|value| format!("{}={}", name.to_string_lossy(), value.to_string_lossy())));
        }
        let path = "PATH=/opt/codex/bin:/opt/tools:/usr/bin";
        assert_eq!(given, ["COMPANY_KEY=k", "OPENAI_API_KEY=of the terminal", path]);
    }

    #[test]
    fn a_line_too_long_is_read_past() {
        let mut input = b"first\n{\"id\":12,\"result\":\"".to_vec();
        input.resize(input.len() + 100, b'x');
        input.extend_from_slice(b"\"}\n1234567890123456789\nlast");
        let mut seen = Vec::new();
        each_line(BufReader::with_capacity(7, &input[..]), 60, |line| {
            seen.push(match line {
                Line::Whole(line) => String::from_utf8_lossy(line).trim().to_string(),
                Line::Skipped(start) => format!("answer to {:?}", answered(&start)),
            });
        });
        assert_eq!(seen, ["first", "answer to Some(12)", "1234567890123456789", "last"]);
        assert_eq!(answered(b"{\"method\":\"x\""), None);
    }
}
