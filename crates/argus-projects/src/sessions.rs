//! The Codex sessions under a Codex home: every rollout file of `sessions/`
//! and `archived_sessions/`, read once and then only where it grew. Keyed by
//! the thread id of each file's `session_meta` line, never by the file name: a
//! file moves when Codex compresses it (`.jsonl` -> `.jsonl.zst`) or archives
//! it, and a thread in which an earlier message was edited goes on in another
//! file, whose name carries a second id.

use crate::lock::writer_locked;
use crate::rollout::{feed, End, Summary};
use crate::util::mtime_ms;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Folders of a Codex home that hold rollout files.
const ROLLOUT_DIRS: [&str; 2] = ["sessions", "archived_sessions"];
/// `sessions/YYYY/MM/DD/<file>` is three deep; the limit only stops a link loop.
const MAX_DEPTH: usize = 6;
/// An open turn with no line written for longer than this is not running.
const RUNNING_IDLE_MS: i64 = 120_000;
/// An open turn idle this long with no writer is stalled.
const STALLED_IDLE_MS: i64 = 600_000;

/// Who started a session, by the `originator` and `source` Codex wrote into it: `argus`,
/// `desktop`, `cli`, `exec`, `ide` or `other`. The program's own name goes first: Codex's
/// server writes the source `vscode` for every client, and a session typed in a terminal
/// runs in such a server too.
pub fn client_of(originator: &str, source: &str) -> &'static str {
    let name = originator.to_ascii_lowercase();
    let is_named = |names: &[&str]| names.iter().any(|known| name.contains(known));
    if name.starts_with("argus") {
        "argus"
    } else if is_named(&["desktop"]) {
        "desktop"
    } else if is_named(&["vscode", "jetbrains", "xcode", "cursor", "ide"]) {
        "ide"
    } else if source == "exec" || is_named(&["exec"]) {
        "exec"
    } else if source == "cli" || is_named(&["cli", "tui"]) {
        "cli"
    } else if source == "vscode" {
        "ide"
    } else {
        "other"
    }
}

/// One session as the scan last read it.
#[derive(Debug, Clone)]
pub(crate) struct Session {
    pub path: PathBuf,
    /// The files of the thread before that one, oldest first.
    pub earlier: Vec<PathBuf>,
    pub archived: bool,
    pub mtime_ms: i64,
    pub summary: Arc<Summary>,
    /// The name Codex's `session_index.jsonl` gives the thread, if any.
    pub name: Option<String>,
}

impl Session {
    pub(crate) fn id(&self) -> &str {
        &self.summary.id
    }

    /// The second id in the file's name; empty for the first file of a thread.
    fn part(&self) -> &str {
        let name = self.path.file_name().and_then(|name| name.to_str());
        name.and_then(argus_usage::rollout_part).unwrap_or("")
    }

    fn is_newer(&self, other: &Session) -> bool {
        (self.activity_ms(), self.archived) > (other.activity_ms(), other.archived)
    }

    /// The files of one thread as one session: the most recently active one, with those that
    /// Codex left behind when an earlier message was edited.
    fn of_thread(mut files: Vec<Session>) -> Option<Session> {
        if files.len() < 2 {
            return files.pop();
        }
        let mut parts: BTreeMap<String, Session> = BTreeMap::new();
        for file in files {
            let part = file.part().to_string();
            if parts.get(&part).is_none_or(|known| file.is_newer(known)) {
                parts.insert(part, file);
            }
        }
        let newest = parts.values().reduce(|a, b| if b.is_newer(a) { b } else { a })?;
        let newest = newest.part().to_string();
        let mut session = parts.remove(&newest)?;
        let mut whole = Summary::clone(&session.summary);
        for earlier in parts.values().rev() {
            whole.add_earlier(&earlier.summary);
        }
        session.earlier = parts.into_values().map(|file| file.path).collect();
        session.summary = Arc::new(whole);
        Some(session)
    }

    /// Unix milliseconds of the newest line, else of the file's last change.
    pub(crate) fn activity_ms(&self) -> i64 {
        if self.summary.last_line_ms > 0 {
            self.summary.last_line_ms
        } else {
            self.mtime_ms
        }
    }

    /// Unix seconds of the last activity.
    pub(crate) fn updated_at(&self) -> i64 {
        self.activity_ms() / 1000
    }

    /// The session's title: Codex's name for the thread, else its first
    /// request (display only; never logged).
    pub(crate) fn title(&self) -> String {
        self.name
            .clone()
            .or_else(|| self.summary.first_request.clone())
            .unwrap_or_default()
    }

    /// Who started it, see [`client_of`].
    pub(crate) fn client(&self) -> &'static str {
        client_of(&self.summary.originator, &self.summary.source)
    }

    /// Whether a turn goes on: one is open, and something was written not long
    /// ago. Not by the lock, which a Codex that crashed leaves behind.
    pub(crate) fn at_work(&self, now_ms: i64) -> bool {
        self.summary.turn_open && now_ms - self.activity_ms().max(self.mtime_ms) <= STALLED_IDLE_MS
    }

    /// Status (desktop/DESIGN.md section 4): from the last turn event in the
    /// file, whether the file is still being written, and whether Codex holds
    /// the thread's writer lock (only asked for, never taken).
    pub(crate) fn status(&self, home: &Path, now_ms: i64) -> &'static str {
        if self.archived {
            return "archived";
        }
        let s = &self.summary;
        let locked = writer_locked(home, &s.id);
        if s.turn_open {
            let idle = now_ms - self.activity_ms().max(self.mtime_ms);
            if idle <= RUNNING_IDLE_MS {
                "running"
            } else if locked || idle <= STALLED_IDLE_MS {
                "waiting"
            } else {
                "stalled"
            }
        } else if locked {
            "idle"
        } else {
            match s.end {
                End::Done => "done",
                End::Failed => "failed",
                End::Interrupted => "interrupted",
                End::None => "idle",
            }
        }
    }
}

/// A rollout file as last read.
struct FileEntry {
    size: u64,
    mtime: i64,
    offset: u64,
    summary: Arc<Summary>,
}

/// The incremental scan of a Codex home.
#[derive(Default)]
pub(crate) struct SessionScan {
    home: Option<PathBuf>,
    files: HashMap<PathBuf, FileEntry>,
    /// (size, mtime) of `session_index.jsonl` and the names read from it.
    names: ((u64, i64), HashMap<String, String>),
}

impl SessionScan {
    /// Read what changed since the last call and return every session, one
    /// per thread id (see [`Session::of_thread`]).
    pub(crate) fn refresh(&mut self, home: &Path) -> Vec<Session> {
        if self.home.as_deref() != Some(home) {
            *self = SessionScan {
                home: Some(home.to_path_buf()),
                ..SessionScan::default()
            };
        }
        let mut found = Vec::new();
        for dir in ROLLOUT_DIRS {
            collect(&home.join(dir), 0, dir == "archived_sessions", &mut found);
        }
        let mut seen = HashMap::with_capacity(found.len());
        for (path, size, mtime, archived) in found {
            let entry = self.files.remove(&path);
            let entry = match entry {
                Some(e) if e.size == size && e.mtime == mtime => Some(e),
                Some(mut e) if size > e.size && path.extension().is_some_and(|x| x == "jsonl") => {
                    match feed(&path, e.offset, Arc::make_mut(&mut e.summary)) {
                        Ok(offset) => {
                            e.offset = offset;
                            e.size = size;
                            e.mtime = mtime;
                            Some(e)
                        }
                        Err(_) => None,
                    }
                }
                _ => {
                    let mut summary = Summary::default();
                    feed(&path, 0, &mut summary).ok().map(|offset| FileEntry {
                        size,
                        mtime,
                        offset,
                        summary: Arc::new(summary),
                    })
                }
            };
            if let Some(e) = entry {
                seen.insert(path, (e, archived));
            }
        }
        self.files.clear();
        self.refresh_names(home);
        let mut threads: HashMap<String, Vec<Session>> = HashMap::new();
        for (path, (entry, archived)) in seen {
            if !entry.summary.id.is_empty() {
                threads.entry(entry.summary.id.clone()).or_default().push(Session {
                    path: path.clone(),
                    earlier: Vec::new(),
                    archived,
                    mtime_ms: entry.mtime,
                    summary: entry.summary.clone(),
                    name: self.names.1.get(&entry.summary.id).cloned(),
                });
            }
            self.files.insert(path, entry);
        }
        let mut sessions: Vec<Session> = threads.into_values().filter_map(Session::of_thread).collect();
        sessions.sort_by(|a, b| b.activity_ms().cmp(&a.activity_ms()).then_with(|| a.id().cmp(b.id())));
        sessions
    }

    /// `session_index.jsonl`: `{id, thread_name, updated_at}` lines, the last
    /// line of a thread wins. Read again only when it changed.
    fn refresh_names(&mut self, home: &Path) {
        let path = home.join("session_index.jsonl");
        let sig = std::fs::metadata(&path).map_or((0, 0), |m| (m.len(), mtime_ms(&m)));
        if sig == self.names.0 {
            return;
        }
        let mut names = HashMap::new();
        if let Ok(text) = std::fs::read_to_string(&path) {
            for line in text.lines() {
                let Ok(v) = serde_json::from_str::<Value>(line) else {
                    continue;
                };
                let id = v.get("id").and_then(Value::as_str).unwrap_or("");
                let name = v.get("thread_name").and_then(Value::as_str).unwrap_or("").trim();
                if !id.is_empty() && !name.is_empty() {
                    names.insert(
                        id.to_string(),
                        crate::util::one_line(name, crate::rollout::SESSION_TITLE_CHARS),
                    );
                }
            }
        }
        self.names = (sig, names);
    }
}

/// Rollout files under `dir`: (path, size, mtime ms, archived).
fn collect(dir: &Path, depth: usize, archived: bool, found: &mut Vec<(PathBuf, u64, i64, bool)>) {
    if depth > MAX_DEPTH {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        let path = entry.path();
        if kind.is_dir() {
            collect(&path, depth + 1, archived, found);
            continue;
        }
        let named = entry
            .file_name()
            .to_str()
            .is_some_and(argus_usage::is_rollout_file_name);
        if !named {
            continue;
        }
        if let Ok(meta) = entry.metadata() {
            found.push((path, meta.len(), mtime_ms(&meta), archived));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::io::Write;

    fn meta(id: &str) -> String {
        format!(
            r#"{{"timestamp":"2026-01-01T00:00:00Z","type":"session_meta","payload":{{"id":"{id}","cwd":"/r","originator":"Codex Desktop"}}}}"#
        ) + "\n"
    }

    #[test]
    fn keyed_by_thread_id_and_read_incrementally() {
        let home = tempfile::tempdir().unwrap();
        let day = home.path().join("sessions/2026/01/01");
        std::fs::create_dir_all(&day).unwrap();
        // The file name's id differs from the thread id inside (a reverted thread).
        let path = day.join("rollout-2026-01-01T00-00-00-11111111-1111-1111-1111-111111111111_x.jsonl");
        std::fs::write(&path, meta("thread-a")).unwrap();
        let mut scan = SessionScan::default();
        let s = scan.refresh(home.path());
        assert_eq!(s.len(), 1);
        assert_eq!(s[0].id(), "thread-a");
        assert_eq!(s[0].client(), "desktop");
        assert_eq!(s[0].status(home.path(), crate::util::now_ms()), "idle");

        let mut f = std::fs::OpenOptions::new().append(true).open(&path).unwrap();
        writeln!(
            f,
            r#"{{"timestamp":"2026-01-01T00:00:01Z","type":"event_msg","payload":{{"type":"task_started"}}}}"#
        )
        .unwrap();
        // A line still being written is not read.
        write!(
            f,
            r#"{{"timestamp":"2026-01-01T00:00:02Z","type":"event_msg","payload":{{"type":"task_compl"#
        )
        .unwrap();
        drop(f);
        let s = scan.refresh(home.path());
        assert_eq!(s[0].summary.turns, 1);
        assert!(s[0].summary.turn_open);
        assert_eq!(s[0].status(home.path(), crate::util::now_ms()), "running");
        // An open turn idle for 11 minutes with no writer lock is stalled;
        // with the lock it waits.
        let later = s[0].activity_ms().max(s[0].mtime_ms) + 11 * 60_000;
        assert_eq!(s[0].status(home.path(), later), "stalled");
        std::fs::create_dir_all(home.path().join("thread-writer-locks")).unwrap();
        let lock = std::fs::File::create(home.path().join("thread-writer-locks/thread-a.lock")).unwrap();
        assert_eq!(s[0].status(home.path(), later), "stalled", "left behind by a crash");
        lock.try_lock().unwrap();
        assert_eq!(s[0].status(home.path(), later), "waiting");

        // Archived: moved and compressed would be another path; the id stays.
        let archived = home.path().join("archived_sessions");
        std::fs::create_dir_all(&archived).unwrap();
        std::fs::rename(
            &path,
            archived.join("rollout-2026-01-01T00-00-00-11111111-1111-1111-1111-111111111111.jsonl"),
        )
        .unwrap();
        let s = scan.refresh(home.path());
        assert_eq!(s.len(), 1);
        assert!(s[0].archived);
        assert_eq!(s[0].status(home.path(), crate::util::now_ms()), "archived");
    }

    #[test]
    fn a_session_is_labelled_by_who_started_it() {
        let client = |originator: &str, source: &str| {
            let summary = Summary {
                originator: originator.into(),
                source: source.into(),
                ..Summary::default()
            };
            let session = Session {
                path: PathBuf::new(),
                earlier: Vec::new(),
                archived: false,
                mtime_ms: 0,
                summary: Arc::new(summary),
                name: None,
            };
            session.client()
        };
        assert_eq!(client("argus", "vscode"), "argus", "a chat of Argus");
        assert_eq!(client("Argus Desktop", "vscode"), "argus");
        assert_eq!(client("Codex Desktop", "vscode"), "desktop");
        assert_eq!(client("codex_vscode", "vscode"), "ide");
        assert_eq!(client("codex_exec", "exec"), "exec", "what the Board starts");
        assert_eq!(client("codex_cli_rs", "cli"), "cli");
        assert_eq!(client("codex-tui", "vscode"), "cli", "typed in a terminal");
        assert_eq!(client("someone", "vscode"), "ide");
        assert_eq!(client("someone", ""), "other");
    }

    /// The file `n` of the thread 1, in which earlier messages were edited, as Codex writes it:
    /// `base` is the file it goes on from, and each turn is what was typed and the tokens it took.
    fn part(day: &Path, n: usize, base: Option<usize>, turns: &[(&str, i64)]) -> PathBuf {
        let id = |n: usize| format!("01a2ab93-0000-7000-8000-{n:012}");
        let name = if n == 1 { id(1) } else { format!("{}_{}", id(1), id(n)) };
        let path = day.join(format!("rollout-2026-01-01T00-{n:02}-00-{name}.jsonl"));
        let line = |second: usize, kind: &str, payload: Value| {
            let at = format!("2026-01-01T00:{n:02}:{second:02}Z");
            json!({ "timestamp": at, "type": kind, "payload": payload }).to_string() + "\n"
        };
        let begun = format!("2026-01-01T00:{n:02}:00Z");
        let mut meta = json!({ "id": id(1), "cwd": "/r", "originator": "codex-tui", "timestamp": begun });
        if let Some(base) = base {
            meta["history_base"] = json!({ "thread_id": id(base), "end_byte_offset": 9 });
        }
        let mut text = line(0, "session_meta", meta);
        for (n, (typed, tokens)) in turns.iter().enumerate() {
            let item = |item: Value| json!({ "type": "item_completed", "item": item });
            let typed = json!({ "type": "UserMessage", "content": [{ "type": "text", "text": typed }] });
            let file = format!("/r/{name}-{n}.txt");
            let change = json!({ "type": "FileChange", "status": "completed", "changes": { file: { "type": "add" } } });
            let used = json!({ "thread_id": id(1), "usage": { "input_tokens": tokens, "output_tokens": 0 },
                "thread_token_usage": { "input_tokens": 1_000 + tokens, "output_tokens": 0 } });
            text += &line(n + 1, "event_msg", json!({ "type": "task_started" }));
            text += &line(n + 1, "event_msg", item(typed));
            text += &line(n + 1, "event_msg", item(change));
            text += &line(n + 1, "token_usage_record", used);
            text += &line(n + 1, "event_msg", json!({ "type": "task_complete" }));
        }
        std::fs::write(&path, text).unwrap();
        path
    }

    #[test]
    fn a_session_keeps_its_past_when_an_earlier_message_is_edited() {
        let home = tempfile::tempdir().unwrap();
        let day = home.path().join("sessions/2026/01/01");
        std::fs::create_dir_all(&day).unwrap();
        let mut scan = SessionScan::default();
        let mut look = || {
            let mut sessions = scan.refresh(home.path());
            assert_eq!(sessions.len(), 1);
            sessions.remove(0)
        };
        let first = part(&day, 1, None, &[("Build it", 10), ("Wrong", 20)]);
        assert_eq!(look().summary.tokens().input, 1_020, "Codex's own count");
        // Edited, and nothing asked since.
        let second = part(&day, 2, Some(1), &[]);
        let s = look();
        assert_eq!((&s.path, &s.earlier), (&second, &vec![first.clone()]));
        assert_eq!((s.title().as_str(), s.summary.turns), ("Build it", 2));
        assert_eq!(s.status(home.path(), crate::util::now_ms()), "done");
        // Edited again, this time a message of the first file.
        part(&day, 2, Some(1), &[("Better", 30)]);
        let third = part(&day, 3, Some(1), &[("Best", 40)]);
        let s = look();
        assert_eq!((&s.path, &s.earlier), (&third, &vec![first.clone(), second.clone()]));
        assert_eq!((s.title().as_str(), s.summary.turns), ("Build it", 4));
        assert_eq!(s.summary.tokens().input, 1_020 + 30 + 40, "all of it was used");
        assert_eq!(s.summary.files.len(), 4);
        assert_eq!(
            s.summary.created_at,
            crate::util::iso_ms("2026-01-01T00:01:00Z").unwrap() / 1000
        );

        // After an edit of the first message the file goes on from none, and in a copy of a
        // conversation from one of that.
        let anew = part(&day, 4, None, &[("Anew", 50)]);
        let s = look();
        assert_eq!((&s.path, s.title().as_str(), s.summary.turns), (&anew, "Build it", 5));
        assert_eq!(s.summary.tokens().input, 1_020 + 30 + 40 + 1_050);
        let other = part(&day, 5, Some(9), &[("Other", 60)]);
        let s = look();
        assert_eq!((&s.path, s.earlier.len(), s.summary.turns), (&other, 4, 6));

        // A copy that somebody made of a file is no part of its own.
        let copy = |of: &Path, to: &str| std::fs::copy(of, day.join(to)).unwrap();
        let name = second.file_stem().unwrap().to_str().unwrap();
        copy(&second, &format!("{name} copy.jsonl"));
        copy(&first, "rollout-first.jsonl");
        assert_eq!((look().earlier.len(), look().summary.turns), (4, 6));
    }

    #[test]
    fn names_from_the_session_index() {
        let home = tempfile::tempdir().unwrap();
        let day = home.path().join("sessions/2026/01/01");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(day.join("rollout-2026-01-01T00-00-00-a.jsonl"), meta("t1")).unwrap();
        std::fs::write(
            home.path().join("session_index.jsonl"),
            "{\"id\":\"t1\",\"thread_name\":\"old\"}\n{\"id\":\"t1\",\"thread_name\":\"Renamed\"}\n",
        )
        .unwrap();
        let s = SessionScan::default().refresh(home.path());
        assert_eq!(s[0].title(), "Renamed");
    }
}
