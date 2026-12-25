//! The Codex sessions under a Codex home: every rollout file of `sessions/`
//! and `archived_sessions/`, read once and then only where it grew. Keyed by
//! the thread id of each file's `session_meta` line, never by the file name: a
//! file moves when Codex compresses it (`.jsonl` -> `.jsonl.zst`) or archives
//! it, and a reverted thread's file name carries a second id.

use crate::lock::writer_locked;
use crate::rollout::{feed, End, Summary};
use crate::util::mtime_ms;
use serde_json::Value;
use std::collections::HashMap;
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

/// One session as the scan last read it.
#[derive(Debug, Clone)]
pub(crate) struct Session {
    pub path: PathBuf,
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

    /// `argus`, `desktop`, `cli`, `exec`, `ide` or `other`, from `originator` and `source`.
    pub(crate) fn client(&self) -> &'static str {
        let o = self.summary.originator.to_ascii_lowercase();
        let src = self.summary.source.as_str();
        // First: a chat of Argus runs in `codex app-server`, which writes the
        // source `vscode` for everybody.
        if o.starts_with("argus") {
            "argus"
        } else if o.contains("desktop") {
            "desktop"
        } else if src == "vscode" || o.contains("vscode") || o.contains("jetbrains") || o.contains("ide") {
            "ide"
        } else if src == "exec" || o == "codex_exec" {
            "exec"
        } else if src == "cli" || o == "codex_cli_rs" || o.contains("tui") {
            "cli"
        } else {
            "other"
        }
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
    /// per thread id (the most recently active file of a thread wins).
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
        let mut by_id: HashMap<String, Session> = HashMap::new();
        for (path, (entry, archived)) in seen {
            if !entry.summary.id.is_empty() {
                let session = Session {
                    path: path.clone(),
                    archived,
                    mtime_ms: entry.mtime,
                    summary: entry.summary.clone(),
                    name: self.names.1.get(&entry.summary.id).cloned(),
                };
                let better = by_id
                    .get(&session.summary.id)
                    .is_none_or(|old| (session.activity_ms(), session.archived) > (old.activity_ms(), old.archived));
                if better {
                    by_id.insert(session.summary.id.clone(), session);
                }
            }
            self.files.insert(path, entry);
        }
        let mut sessions: Vec<Session> = by_id.into_values().collect();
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
        assert_eq!(client("someone", ""), "other");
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
