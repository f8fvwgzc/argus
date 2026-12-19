//! Moving the daemon's data folder from `~/.lge` to `~/.argus`.
//!
//! Only `argus serve` (when no data folder is given) and `argus migrate` move
//! it; every other command reads the folder where it is
//! ([`argus_core::names::data_dir`]). The move is one `rename(2)` of the whole
//! folder, so each LadybugDB file moves with its write-ahead log, followed by a
//! link `~/.lge -> .argus` that keeps old paths working (an old LaunchAgent's
//! log path, old scripts, the old uninstaller's `rm -rf ~/.lge`, which removes
//! only the link). Nothing is ever copied and deleted.
//!
//! The move is refused, and the daemon serves from `~/.lge` as it is, while
//! another process may write there: a rename keeps open files open, and an old
//! daemon would go on writing into the moved files. So a daemon must not answer
//! at the address, `lsof` must list no other process with a file under `~/.lge`
//! open, and only one move runs at a time (the lock file `~/.argus.migrating`).

use argus_core::names::{self, HOME_DIR, LEGACY_HOME_DIR};
use argus_proxy::enhance::{DEFAULTS_RECORD, LEGACY_DEFAULTS_RECORD};
use serde_json::{json, Value};
use std::io::{ErrorKind, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The lock file beside the two folders, made with `O_EXCL` while a move runs.
pub const LOCK_FILE: &str = ".argus.migrating";

/// How the checks before a move see the machine: [`health_answers`] and
/// [`lsof_pids`] on the real one, stand-ins in tests.
pub struct Probe<'a> {
    /// True when a daemon answers at the address `serve` is about to use.
    pub daemon_answers: &'a dyn Fn() -> bool,
    /// The processes that have a file under the folder open; an error when
    /// that cannot be told (no `lsof`).
    pub open_pids: &'a dyn Fn(&Path) -> Result<Vec<u32>, String>,
}

/// What became of the old folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// It was moved and the link made.
    Moved,
    /// A dry run: every check passed, nothing was changed.
    WouldMove,
    /// Nothing to move: no `~/.lge`, or it is already the link.
    Nothing,
    /// Both folders hold data: `~/.argus` is used, `~/.lge` is left in place.
    Kept,
    /// A check failed or the rename did: `~/.lge` stays as it is.
    Refused,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub kind: Kind,
    pub from: PathBuf,
    pub to: PathBuf,
    /// Why nothing moved, or what went wrong after the move.
    pub reason: Option<String>,
    pub dry_run: bool,
}

impl Outcome {
    pub fn moved(&self) -> bool {
        self.kind == Kind::Moved
    }

    /// `{"ok", "from", "to", "moved", "reason", "dry_run"}`; `ok` is false only for a refusal.
    pub fn to_json(&self) -> Value {
        json!({
            "ok": self.kind != Kind::Refused,
            "from": self.from.to_string_lossy(),
            "to": self.to.to_string_lossy(),
            "moved": self.moved(),
            "reason": self.reason,
            "dry_run": self.dry_run,
        })
    }

    /// One line for a person; `None` when there is nothing worth saying (no old folder).
    pub fn message(&self) -> Option<String> {
        let (from, to) = (self.from.display(), self.to.display());
        let reason = self.reason.as_deref().unwrap_or("");
        Some(match self.kind {
            Kind::Moved if reason.is_empty() => format!("moved {from} to {to}; {from} is now a link to it"),
            Kind::Moved => format!("moved {from} to {to}, but {reason}"),
            Kind::WouldMove => format!("{from} would move to {to} (dry run: nothing was changed)"),
            Kind::Nothing => return None,
            Kind::Kept => reason.to_string(),
            Kind::Refused => format!("{from} was not moved: {reason}"),
        })
    }
}

/// Move `<home>/.lge` to `<home>/.argus` when nothing uses it (see the module
/// documentation). A dry run makes the same checks and changes nothing.
pub fn migrate(home: &Path, dry_run: bool, probe: &Probe) -> Outcome {
    let from = home.join(LEGACY_HOME_DIR);
    let to = home.join(HOME_DIR);
    let outcome = |kind: Kind, reason: Option<String>| Outcome {
        kind,
        from: from.clone(),
        to: to.clone(),
        reason,
        dry_run,
    };
    let refuse = |reason: String| outcome(Kind::Refused, Some(reason));

    match std::fs::symlink_metadata(&from) {
        Err(e) if e.kind() == ErrorKind::NotFound => return outcome(Kind::Nothing, None),
        Err(e) => return refuse(format!("cannot read {}: {e}", from.display())),
        Ok(m) if m.file_type().is_symlink() => return outcome(Kind::Nothing, None),
        Ok(m) if !m.is_dir() => return refuse(format!("{} is not a folder", from.display())),
        Ok(_) => {}
    }
    match std::fs::symlink_metadata(&to) {
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return refuse(format!("cannot read {}: {e}", to.display())),
        Ok(m) if !m.is_dir() || m.file_type().is_symlink() => {
            return refuse(format!("{} exists and is not a folder", to.display()))
        }
        Ok(_) if names::holds_data(&to) => {
            return outcome(
                Kind::Kept,
                Some(format!(
                    "both {} and {} hold data: {} is used and {} was left in place",
                    to.display(),
                    from.display(),
                    to.display(),
                    from.display()
                )),
            )
        }
        // An empty folder is replaced by the rename; one with other files
        // (a log, the desktop app's settings) is not touched.
        Ok(_) if !is_empty_dir(&to) => {
            return refuse(format!(
                "{} already holds files; move them aside (or move {} by hand) and start again",
                to.display(),
                from.display()
            ))
        }
        Ok(_) => {}
    }

    let lock_path = home.join(LOCK_FILE);
    let busy = format!(
        "another move is running ({} exists; delete it if no `argus serve` or `argus migrate` is running)",
        lock_path.display()
    );
    let _lock = if dry_run {
        if lock_path.exists() {
            return refuse(busy);
        }
        None
    } else {
        match Lock::take(&lock_path) {
            Ok(lock) => Some(lock),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => return refuse(busy),
            Err(e) => return refuse(format!("cannot create {}: {e}", lock_path.display())),
        }
    };

    if (probe.daemon_answers)() {
        return refuse(
            "a daemon answers at the address; stop it first, or it would keep writing into the moved files".into(),
        );
    }
    match (probe.open_pids)(&from) {
        Err(e) => return refuse(format!("cannot tell which processes use it ({e})")),
        Ok(pids) => {
            let own = std::process::id();
            let others: Vec<String> = pids.iter().filter(|p| **p != own).map(u32::to_string).collect();
            if !others.is_empty() {
                return refuse(format!(
                    "process(es) {} have files in it open; stop them first (an old daemon, `lge mcp` or `lge index`)",
                    others.join(", ")
                ));
            }
        }
    }
    if dry_run {
        return outcome(Kind::WouldMove, None);
    }

    if let Err(e) = std::fs::rename(&from, &to) {
        return refuse(format!("the rename failed ({e}); nothing is copied, move it by hand"));
    }
    let mut problems = Vec::new();
    if let Err(e) = link(&from) {
        problems.push(format!("the link {} could not be made ({e})", from.display()));
    }
    let prompts = to.join("prompts");
    let (old_record, new_record) = (prompts.join(LEGACY_DEFAULTS_RECORD), prompts.join(DEFAULTS_RECORD));
    if old_record.is_file() && !new_record.exists() {
        if let Err(e) = std::fs::rename(&old_record, &new_record) {
            problems.push(format!("{} could not be renamed ({e})", old_record.display()));
        }
    }
    outcome(Kind::Moved, (!problems.is_empty()).then(|| problems.join("; ")))
}

/// True when something at `host:port` answers `GET /health` with HTTP. A
/// wildcard address is asked on the loopback one.
pub fn health_answers(host: &str, port: u16) -> bool {
    let host = match host {
        "0.0.0.0" | "" => "127.0.0.1",
        "::" | "[::]" => "::1",
        h => h.trim_start_matches('[').trim_end_matches(']'),
    };
    let Ok(addrs) = (host, port).to_socket_addrs() else {
        return false;
    };
    for addr in addrs {
        let Ok(mut stream) = TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else {
            continue;
        };
        let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
        if stream
            .write_all(b"GET /health HTTP/1.0\r\nHost: localhost\r\nConnection: close\r\n\r\n")
            .is_err()
        {
            continue;
        }
        let mut head = [0u8; 5];
        if stream.read_exact(&mut head).is_ok() && &head == b"HTTP/" {
            return true;
        }
    }
    false
}

/// The processes `lsof` lists with a file under `dir` open.
pub fn lsof_pids(dir: &Path) -> Result<Vec<u32>, String> {
    for program in ["/usr/sbin/lsof", "/usr/bin/lsof", "lsof"] {
        let out = match std::process::Command::new(program)
            .arg("-t")
            .arg("+D")
            .arg(dir)
            .output()
        {
            Ok(out) => out,
            Err(e) if e.kind() == ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{program}: {e}")),
        };
        // lsof exits with 1 when it lists nothing.
        let stdout = String::from_utf8_lossy(&out.stdout);
        if !out.status.success() && !stdout.trim().is_empty() {
            return Err(format!(
                "{program} failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        return Ok(stdout.lines().filter_map(|l| l.trim().parse().ok()).collect());
    }
    Err("lsof is not installed".into())
}

fn is_empty_dir(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_none())
}

#[cfg(unix)]
fn link(at: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(HOME_DIR, at)
}

#[cfg(not(unix))]
fn link(_at: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(
        ErrorKind::Unsupported,
        "links are made on Unix only",
    ))
}

/// The lock file, removed when dropped.
struct Lock(PathBuf);

impl Lock {
    fn take(path: &Path) -> std::io::Result<Lock> {
        let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(path)?;
        let _ = writeln!(file, "{}", std::process::id());
        Ok(Lock(path.to_path_buf()))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use argus_store::{GraphStore, Store};
    use std::net::TcpListener;

    fn quiet() -> bool {
        false
    }

    fn nobody(_: &Path) -> Result<Vec<u32>, String> {
        Ok(Vec::new())
    }

    fn probe<'a>() -> Probe<'a> {
        Probe {
            daemon_answers: &quiet,
            open_pids: &nobody,
        }
    }

    /// A home with an old data folder: a real usage log, one graph, settings and the prompts record.
    fn old_home() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        let old = home.path().join(".lge");
        std::fs::create_dir_all(old.join("graphs/demo-0a1b2c3d")).unwrap();
        std::fs::create_dir_all(old.join("prompts")).unwrap();
        std::fs::write(old.join("daemon.json"), r#"{"repos":["/work/demo"],"settings":{}}"#).unwrap();
        std::fs::write(old.join("graphs/demo-0a1b2c3d/root.txt"), "/work/demo").unwrap();
        std::fs::write(old.join("prompts/.lge-defaults"), "{}").unwrap();
        let usage = Store::open_without_fts(&old.join("usage.lbug")).unwrap();
        drop(usage);
        let graph = Store::open_without_fts(&old.join("graphs/demo-0a1b2c3d/graph.lbug")).unwrap();
        drop(graph);
        home
    }

    #[cfg(unix)]
    #[test]
    fn the_old_folder_moves_whole_and_a_link_takes_its_place() {
        let home = old_home();
        let h = home.path();
        let out = migrate(h, false, &probe());
        assert_eq!(out.kind, Kind::Moved, "{out:?}");
        assert_eq!(out.reason, None);
        assert!(h.join(".argus/daemon.json").is_file());
        assert!(h.join(".argus/graphs/demo-0a1b2c3d/root.txt").is_file());
        assert!(h.join(".argus/prompts/.argus-defaults").is_file());
        assert!(!h.join(".argus/prompts/.lge-defaults").exists());
        let link = std::fs::read_link(h.join(".lge")).unwrap();
        assert_eq!(link, Path::new(".argus"));
        assert!(!h.join(LOCK_FILE).exists());
        assert_eq!(names::data_dir(h), h.join(".argus"));
        // Both stores open at the new place, and through the link.
        let usage = Store::open_without_fts(&h.join(".argus/usage.lbug")).unwrap();
        drop(usage);
        let graph = Store::open_without_fts(&h.join(".lge/graphs/demo-0a1b2c3d/graph.lbug")).unwrap();
        assert!(graph.stats().is_ok());
        drop(graph);
        let json = out.to_json();
        assert_eq!(
            (json["ok"].as_bool(), json["moved"].as_bool()),
            (Some(true), Some(true))
        );

        // A second run finds the link and does nothing.
        let again = migrate(h, false, &probe());
        assert_eq!(again.kind, Kind::Nothing);
        assert_eq!(again.message(), None);
    }

    #[test]
    fn a_dry_run_checks_and_changes_nothing() {
        let home = old_home();
        let h = home.path();
        let out = migrate(h, true, &probe());
        assert_eq!(out.kind, Kind::WouldMove, "{out:?}");
        assert!(h.join(".lge").is_dir() && !h.join(".lge").is_symlink());
        assert!(!h.join(".argus").exists() && !h.join(LOCK_FILE).exists());
        assert_eq!(out.to_json()["dry_run"], true);
    }

    #[test]
    fn a_daemon_answering_at_the_address_stops_the_move() {
        let home = old_home();
        let h = home.path();
        let listener = (8890..=8899)
            .find_map(|p| TcpListener::bind(("127.0.0.1", p)).ok())
            .expect("a free port in 8890-8899");
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (mut conn, _) = listener.accept().unwrap();
            let mut buf = [0u8; 512];
            let _ = conn.read(&mut buf);
            let body = r#"{"ok":true}"#;
            let _ = write!(conn, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        });
        let answers = || health_answers("127.0.0.1", port);
        let out = migrate(
            h,
            false,
            &Probe {
                daemon_answers: &answers,
                open_pids: &nobody,
            },
        );
        server.join().unwrap();
        assert_eq!(out.kind, Kind::Refused, "{out:?}");
        assert!(out.reason.as_deref().unwrap().contains("a daemon answers"));
        assert!(h.join(".lge/daemon.json").is_file() && !h.join(".lge").is_symlink());
        assert!(!h.join(".argus").exists() && !h.join(LOCK_FILE).exists());
        assert_eq!(out.to_json()["ok"], false);
        // Nothing listens there any more.
        assert!(!health_answers("127.0.0.1", port));
    }

    #[test]
    fn another_process_with_files_open_stops_the_move() {
        let home = old_home();
        let h = home.path();
        let other = |_: &Path| Ok(vec![std::process::id(), 4242]);
        let out = migrate(
            h,
            false,
            &Probe {
                daemon_answers: &quiet,
                open_pids: &other,
            },
        );
        assert_eq!(out.kind, Kind::Refused);
        assert!(out.reason.as_deref().unwrap().contains("4242"), "{out:?}");
        assert!(!out.reason.as_deref().unwrap().contains(&std::process::id().to_string()));
        let unknown = |_: &Path| Err("lsof is not installed".to_string());
        let out = migrate(
            h,
            false,
            &Probe {
                daemon_answers: &quiet,
                open_pids: &unknown,
            },
        );
        assert_eq!(out.kind, Kind::Refused);
        assert!(h.join(".lge/daemon.json").is_file() && !h.join(".argus").exists());
    }

    #[test]
    fn a_new_folder_with_other_files_is_never_overwritten() {
        let home = old_home();
        let h = home.path();
        std::fs::create_dir(h.join(".argus")).unwrap();
        std::fs::write(h.join(".argus/app.json"), "{}").unwrap();
        let out = migrate(h, false, &probe());
        assert_eq!(out.kind, Kind::Refused, "{out:?}");
        assert!(h.join(".argus/app.json").is_file() && h.join(".lge/daemon.json").is_file());
        // Until it moves, the old folder is the one read.
        assert_eq!(names::data_dir(h), h.join(".lge"));

        // An empty one is replaced.
        std::fs::remove_file(h.join(".argus/app.json")).unwrap();
        assert_eq!(migrate(h, false, &probe()).kind, Kind::Moved);
        assert!(h.join(".argus/daemon.json").is_file());
    }

    #[test]
    fn both_folders_with_data_leave_the_old_one_in_place() {
        let home = old_home();
        let h = home.path();
        std::fs::create_dir(h.join(".argus")).unwrap();
        std::fs::write(h.join(".argus/daemon.json"), "{}").unwrap();
        let out = migrate(h, false, &probe());
        assert_eq!(out.kind, Kind::Kept);
        assert!(out.message().unwrap().contains("left in place"));
        assert!(h.join(".lge/daemon.json").is_file() && !h.join(".lge").is_symlink());
    }

    #[test]
    fn a_held_lock_means_another_move_is_running() {
        let home = old_home();
        let h = home.path();
        std::fs::write(h.join(LOCK_FILE), "1").unwrap();
        for dry_run in [false, true] {
            let out = migrate(h, dry_run, &probe());
            assert_eq!(out.kind, Kind::Refused);
            assert!(out.reason.as_deref().unwrap().contains("another move is running"));
        }
        assert!(h.join(LOCK_FILE).exists(), "someone else's lock is not removed");
    }

    #[test]
    fn nothing_to_do_without_an_old_folder() {
        let home = tempfile::tempdir().unwrap();
        let out = migrate(home.path(), false, &probe());
        assert_eq!(out.kind, Kind::Nothing);
        assert!(!home.path().join(".argus").exists());
    }

    #[test]
    fn lsof_lists_a_file_held_open_by_this_process() {
        let dir = tempfile::tempdir().unwrap();
        let held = std::fs::File::create(dir.path().join("held")).unwrap();
        match lsof_pids(dir.path()) {
            Ok(pids) => assert!(pids.contains(&std::process::id()), "{pids:?}"),
            // Not every machine has lsof; the move is refused there.
            Err(e) => assert!(e.contains("lsof"), "{e}"),
        }
        drop(held);
    }
}
