//! `argus install`: puts this very binary in place as `~/.local/bin/argus` and starts it. The
//! desktop app runs it from its own `Contents/Helpers/argus`, so that an install from the .dmg
//! needs neither Rust nor Homebrew; `scripts/install-macos.sh` does the same from a checkout.
//!
//! 1. Refused when the installed argus is newer than this one.
//! 2. This one is copied beside it and must run; the full-text search extension is installed
//!    (a failure, such as no network, is only a note); then the copy takes the place of the old
//!    one, which stays as `argus.prev`, and `lge` becomes a link to it. All this time the old
//!    daemon runs.
//! 3. The old daemon stops, `~/.lge` moves to `~/.argus`, and the new daemon starts, at login too
//!    unless told otherwise. When it does not answer with this version, the old binary comes
//!    back and is started again; after a first install nothing stays installed.
//!
//! Only one install or update runs at a time.

use super::binary::{check_runs, io_fail, lock, make_executable, sibling, swap};
use super::daemon::{render_status, Daemon, DaemonStatus, Places, Target};
use super::host::{Host, System};
use super::update::{is_newer, VERSION};
use super::{finish, Failure, Outcome};
use argus_core::names::{BIN, LEGACY_BIN, LEGACY_HOME_DIR};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long the download of the search extension (1 MB) may take.
const SETUP_WAIT: Duration = Duration::from_secs(90);

#[derive(clap::Args)]
pub struct InstallArgs {
    /// Print one JSON object on stdout (for the desktop app and scripts).
    #[arg(long)]
    pub json: bool,
    /// The daemon's port. Default: the port of ARGUS_DAEMON, else the installed LaunchAgent's, else 8787.
    #[arg(long)]
    pub port: Option<u16>,
    /// Start the daemon now, but not at login. A login item from before is kept.
    #[arg(long)]
    pub no_login_item: bool,
}

/// Installs the binary at `source`.
struct Installer<'a> {
    host: &'a dyn Host,
    home: PathBuf,
    source: PathBuf,
    target: Target,
    login_item: bool,
}

/// What was there before, to go back to.
struct Before {
    /// The installed binary, when it is another one than the source.
    binary: Option<PathBuf>,
    version: Option<String>,
    running: bool,
    login_item: bool,
    workspaces: Vec<String>,
}

impl Installer<'_> {
    fn bin(&self) -> PathBuf {
        self.home.join(".local/bin").join(BIN)
    }

    /// The daemon as `binary` runs it, with the data folder where it is now.
    fn daemon(&self, binary: &Path) -> Daemon<'_> {
        Daemon {
            host: self.host,
            places: Places::new(&self.home, binary),
            target: self.target.clone(),
        }
    }

    fn before(&self) -> (Before, DaemonStatus) {
        let bin = self.bin();
        // An install from before the rename has only `lge`.
        let installed = [bin.clone(), bin.with_file_name(LEGACY_BIN)]
            .into_iter()
            .find(|p| p.is_file());
        let version = installed.as_ref().and_then(|p| {
            let out = self.host.run(&p.to_string_lossy(), &["--version".into()], None);
            let last = out.stdout.split_whitespace().last().map(str::to_string);
            last.filter(|_| out.ok())
        });
        let daemon = self.daemon(&bin);
        let status = daemon.status();
        let before = Before {
            binary: installed.filter(|p| p.canonicalize().ok() != self.source.canonicalize().ok()),
            version,
            running: status.running,
            login_item: daemon.places.plist().exists() || daemon.places.legacy_plist().exists(),
            workspaces: daemon.current_workspaces(),
        };
        (before, status)
    }

    /// This very binary is the installed one (`~/.local/bin/argus install`).
    fn is_in_place(&self) -> bool {
        let installed = self.bin().canonicalize();
        installed.is_ok_and(|bin| Some(bin) == self.source.canonicalize().ok())
    }

    fn install(&self) -> Outcome<DaemonStatus> {
        let bin = self.bin();
        let _lock = lock(&bin.with_file_name("")).map_err(|f| f.with_state(&self.daemon(&bin).status()))?;
        let (before, status) = self.before();
        if let Some(installed) = before.version.as_deref().filter(|v| is_newer(v, VERSION)) {
            return Err(Failure::new(format!(
                "Argus {installed} is installed, which is newer than this one ({VERSION}). Nothing was changed."
            ))
            .with_state(&status));
        }
        let mut notes = Vec::new();
        self.put_in_place(&mut notes).map_err(|f| f.with_state(&status))?;
        let started = self.link_old_name().and_then(|()| self.restart(&before, &mut notes));
        let status = started.map_err(|f| self.roll_back(&before, &f.error))?;
        let at_login = if status.installed {
            " It starts when you log in."
        } else {
            ""
        };
        notes.insert(0, format!("Argus {VERSION} is installed and running.{at_login}"));
        Ok(status.with_message(notes.join(" ")))
    }

    /// Copy the source beside the installed binary, run the copy once, and swap the two. Nothing
    /// to copy when the source is the installed one.
    fn put_in_place(&self, notes: &mut Vec<String>) -> Outcome<()> {
        let bin = self.bin();
        if self.is_in_place() {
            notes.extend(self.search_extension());
            return Ok(());
        }
        let new = sibling(&bin, "new");
        let _ = std::fs::remove_file(&new);
        // Only the bytes, with the signature in them: not the mark macOS puts on files from a download.
        let copied = std::fs::File::create(&new).and_then(|mut to| {
            std::io::copy(&mut std::fs::File::open(&self.source)?, &mut to)?;
            to.sync_all()
        });
        copied.map_err(|e| io_fail(format!("cannot write {}", new.display()), e))?;
        make_executable(&new)?;
        check_runs(self.host, &new, VERSION)?;
        notes.extend(self.search_extension());
        swap(&new, &bin).map(drop)
    }

    /// `argus setup`: full-text search. Without it, search matches plain text.
    fn search_extension(&self) -> Option<String> {
        let db = Places::new(&self.home, &self.source).data.join("setup/graph.lbug");
        let args = ["--db".into(), db.to_string_lossy().to_string(), "setup".into()];
        let out = self.host.run_for(&self.source.to_string_lossy(), &args, SETUP_WAIT);
        (!out.ok()).then(|| {
            format!(
                "The full-text search could not be added ({}), so search matches plain text until you run argus setup.",
                out.why()
            )
        })
    }

    /// From the running old daemon to the running new one.
    fn restart(&self, before: &Before, notes: &mut Vec<String>) -> Outcome<DaemonStatus> {
        let bin = self.bin();
        let stopped = self.daemon(&bin).stop()?;
        // One of the same version that is still there would pass for the new one.
        if stopped.running {
            let why = stopped.message.unwrap_or_default();
            return Err(Failure::new(format!("the running daemon could not be stopped: {why}")));
        }
        notes.extend(self.move_data());
        let daemon = self.daemon(&bin);
        let status = if self.login_item || before.login_item {
            daemon.install(&before.workspaces)?
        } else {
            daemon.start(&before.workspaces)?
        };
        match status.version.as_deref() {
            Some(VERSION) => Ok(status),
            other => Err(Failure::new(format!(
                "the daemon at {} reports version {}",
                status.url,
                other.unwrap_or("none")
            ))),
        }
    }

    fn old_name_is_linked(&self) -> bool {
        let old = self.bin().with_file_name(LEGACY_BIN);
        std::fs::read_link(old).is_ok_and(|to| to == Path::new(BIN))
    }

    /// `lge -> argus`, so old scripts and MCP registrations keep working. A binary of that name is
    /// kept as `lge.prev`.
    fn link_old_name(&self) -> Outcome<()> {
        if self.old_name_is_linked() {
            return Ok(());
        }
        let old = self.bin().with_file_name(LEGACY_BIN);
        let fail = |e| io_fail(format!("cannot make {} a link to {BIN}", old.display()), e);
        if old.symlink_metadata().is_ok() {
            std::fs::rename(&old, sibling(&old, "prev")).map_err(fail)?;
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(BIN, &old).map_err(fail)?;
        Ok(())
    }

    /// `argus migrate`, when there is a `~/.lge` from before the rename. Refused, it stays in use.
    fn move_data(&self) -> Option<String> {
        let old = self.home.join(LEGACY_HOME_DIR);
        if !old.is_dir() || old.is_symlink() {
            return None;
        }
        let args = ["migrate".into(), "--port".into(), self.target.port.to_string()];
        let out = self.host.run(&self.bin().to_string_lossy(), &args, Some(&self.home));
        (!out.ok()).then(|| format!("The data stays in {}: {}.", old.display(), out.why()))
    }

    /// Put back and start what was there before; the failure to report.
    fn roll_back(&self, before: &Before, why: &str) -> Failure {
        let bin = self.bin();
        let new = self.daemon(&bin);
        // Stopped first: `uninstall` keeps a daemon that runs.
        let _ = new.stop();
        if !before.login_item {
            let _ = new.uninstall();
        }
        let failure = |text: String| Failure::new(text).with_state(&new.status());
        let Some(old) = &before.binary else {
            if self.is_in_place() {
                return failure(format!("Argus {VERSION} did not start: {why}"));
            }
            let _ = std::fs::remove_file(&bin);
            if self.old_name_is_linked() {
                let _ = std::fs::remove_file(bin.with_file_name(LEGACY_BIN));
            }
            return failure(format!(
                "Argus {VERSION} is not installed, because it did not start: {why}"
            ));
        };
        let version = before.version.as_deref().unwrap_or("from before");
        let kept = sibling(old, "prev");
        if let Err(e) = std::fs::rename(&kept, old) {
            return failure(format!(
                "Argus {VERSION} did not start ({why}), and the old one could not be put back ({e}): move {} to {}",
                kept.display(),
                old.display()
            ));
        }
        if *old != bin {
            let _ = std::fs::remove_file(&bin);
        }
        let daemon = self.daemon(old);
        let again = if before.login_item {
            daemon.install(&before.workspaces)
        } else if before.running {
            daemon.start(&before.workspaces)
        } else {
            return failure(format!(
                "Argus {VERSION} did not start ({why}). Argus {version} is back."
            ));
        };
        failure(match again {
            Ok(_) => format!("Argus {VERSION} did not start ({why}). Argus {version} is back and runs again."),
            Err(e) => format!(
                "Argus {VERSION} did not start ({why}). Argus {version} is back, but it did not start either: {}",
                e.error
            ),
        })
    }
}

/// `argus install`.
pub fn run(args: &InstallArgs) -> anyhow::Result<()> {
    let places = match Places::detect() {
        Ok(places) if cfg!(target_os = "macos") => places,
        Ok(_) => {
            let failure = Failure::new("argus install is for macOS; on Linux use Docker, or put argus on your PATH");
            return finish::<DaemonStatus>(args.json, Err(failure), render_status);
        }
        Err(failure) => return finish::<DaemonStatus>(args.json, Err(failure), render_status),
    };
    let env = std::env::var("ARGUS_DAEMON").ok();
    let (home, source) = (places.home.clone(), places.binary.clone());
    let installer = Installer {
        host: &System,
        home,
        source,
        target: Daemon::new(&System, places, args.port, env.as_deref()).target,
        login_item: !args.no_login_item,
    };
    finish(args.json, installer.install(), render_status)
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::super::daemon::plist_xml;
    use super::super::host::fake::FakeHost;
    use super::super::host::Output;
    use super::*;
    use argus_core::names::LEGACY_LAUNCHD_LABEL;
    use serde_json::{json, Value};

    /// A home, and the app's helper in it.
    fn home() -> tempfile::TempDir {
        let home = tempfile::tempdir().unwrap();
        write(&home.path().join("Argus.app/Contents/Helpers/argus"), "new");
        home
    }

    fn write(path: &Path, text: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(path: impl AsRef<Path>) -> String {
        std::fs::read_to_string(path).unwrap()
    }

    fn installer<'a>(host: &'a FakeHost, home: &Path, login_item: bool) -> Installer<'a> {
        let source = home.join("Argus.app/Contents/Helpers/argus");
        Installer {
            host,
            home: home.to_path_buf(),
            target: Daemon::new(host, Places::new(home, &source), None, None).target,
            source,
            login_item,
        }
    }

    fn says(version: &str) -> Vec<Output> {
        vec![Output::new(0, &format!("argus {version}\n"), "")]
    }

    fn health(version: &str) -> Option<Value> {
        Some(json!({"ok": true, "version": version}))
    }

    /// A machine whose new binary runs, and whose daemon answers as `health` says.
    fn host(health: Vec<Option<Value>>) -> FakeHost {
        let host = FakeHost::new();
        host.answer("argus.new", says(VERSION));
        host.healths(health);
        host
    }

    #[test]
    fn a_first_install_copies_links_and_starts_at_login() {
        let home = home();
        let host = host([vec![None; 4], vec![health(VERSION)]].concat());
        let status = installer(&host, home.path(), true).install().unwrap();
        let bin = home.path().join(".local/bin");
        assert_eq!(read(bin.join("argus")), "new");
        assert_eq!(std::fs::read_link(bin.join("lge")).unwrap(), Path::new("argus"));
        assert!(!bin.join("argus.new").exists() && !bin.join("argus.prev").exists());
        assert!(status.running && status.installed, "{status:?}");
        assert_eq!(status.binary, bin.join("argus").to_string_lossy());
        let message = status.message.unwrap();
        assert_eq!(
            message,
            format!("Argus {VERSION} is installed and running. It starts when you log in.")
        );
        let setup = home.path().join(".argus/setup/graph.lbug");
        assert_eq!(
            host.calls_to("argus --db"),
            [format!("argus --db {} setup", setup.display())]
        );
        assert!(
            host.calls_to("argus migrate").is_empty(),
            "there is no old folder to move"
        );
    }

    #[test]
    fn an_update_keeps_the_old_binary_and_the_folders_of_the_running_daemon() {
        let home = home();
        let bin = home.path().join(".local/bin/argus");
        write(&bin, "old");
        let host = host([vec![health("0.0.9")], vec![None; 3], vec![health(VERSION)]].concat());
        host.answer("argus --version", says("0.0.9"));
        host.answer("argus --db", vec![Output::new(1, "", "no network")]);
        let listening = Output::new(0, "10\n", "");
        host.answer(
            "lsof",
            vec![listening.clone(), listening.clone(), listening, Output::new(1, "", "")],
        );
        host.answer(
            "ps",
            vec![Output::new(0, "/x/argus serve --port 8787 --workspace /w\n", "")],
        );
        let status = installer(&host, home.path(), false).install().unwrap();
        assert_eq!((read(&bin), read(sibling(&bin, "prev"))), ("new".into(), "old".into()));
        assert_eq!(host.calls_to("terminate"), ["terminate 10"]);
        assert_eq!(
            host.calls_to("spawn"),
            [format!("spawn {} serve --port 8787 --workspace /w", bin.display())]
        );
        assert!(!status.installed, "no login item was asked for");
        let message = status.message.unwrap();
        assert!(
            message.contains("no network") && !message.contains("log in"),
            "{message}"
        );
    }

    #[test]
    fn a_newer_one_is_left_alone() {
        let home = home();
        let bin = home.path().join(".local/bin/argus");
        write(&bin, "newer");
        let host = host(vec![health("99.0.0")]);
        host.answer("argus --version", says("99.0.0"));
        let failure = installer(&host, home.path(), true).install().unwrap_err();
        assert!(failure.error.contains("99.0.0"), "{}", failure.error);
        assert_eq!(failure.to_json()["running"], true, "the state is reported with it");
        assert_eq!(read(&bin), "newer");
        for changing in ["launchctl boot", "terminate", "spawn", "argus --db", "argus.new"] {
            assert!(host.calls_to(changing).is_empty(), "{:?}", host.calls());
        }
    }

    #[test]
    fn the_old_one_comes_back_when_the_new_one_does_not_answer() {
        let home = home();
        let bin = home.path().join(".local/bin/argus");
        write(&bin, "old");
        // More polls without an answer than one start waits for.
        let host = host([vec![health("0.0.9")], vec![None; 140], vec![health("0.0.9")]].concat());
        host.answer("argus --version", says("0.0.9"));
        let installer = installer(&host, home.path(), true);
        let failure = installer.install().unwrap_err();
        assert!(
            failure.error.contains("Argus 0.0.9 is back and runs again"),
            "{}",
            failure.error
        );
        assert_eq!(read(&bin), "old");
        assert!(!sibling(&bin, "prev").exists());
        // It did not start at login before, and does not now.
        assert!(!installer.daemon(&bin).places.plist().exists());
        assert_eq!(
            host.calls_to("spawn"),
            [format!("spawn {} serve --port 8787", bin.display())]
        );
    }

    #[test]
    fn a_first_install_that_does_not_start_leaves_nothing() {
        let home = home();
        let host = host(vec![None]);
        host.answer("lsof", vec![Output::new(0, "10\n", "")]);
        host.answer("ps", vec![Output::new(0, "/x/other\n", "")]);
        let installer = installer(&host, home.path(), true);
        let failure = installer.install().unwrap_err();
        for part in [
            "is not installed",
            "port 8787 is in use",
            "pid 10: /x/other",
            "quit it and try again",
        ] {
            assert!(failure.error.contains(part), "{}", failure.error);
        }
        let left = std::fs::read_dir(home.path().join(".local/bin")).unwrap().count();
        assert_eq!(
            left, 0,
            "no argus and no lge: the next start of the app offers it again"
        );
        assert!(!installer.daemon(&installer.bin()).places.plist().exists());
        assert!(host.calls_to("terminate").is_empty(), "the other program is left alone");
    }

    #[test]
    fn the_installed_one_stays_when_it_cannot_start_itself() {
        let home = home();
        let bin = home.path().join(".local/bin/argus");
        write(&bin, "here");
        let host = host(vec![None]);
        host.answer("argus --version", says(VERSION));
        host.answer("lsof", vec![Output::new(0, "10\n", "")]);
        host.answer("ps", vec![Output::new(0, "/x/other\n", "")]);
        let installer = Installer {
            source: bin.clone(),
            ..installer(&host, home.path(), true)
        };
        let failure = installer.install().unwrap_err();
        assert!(failure.error.contains("did not start: port 8787"), "{}", failure.error);
        assert_eq!(read(&bin), "here");
    }

    #[test]
    fn two_installs_do_not_run_at_the_same_time() {
        let home = home();
        let bin = home.path().join(".local/bin/argus");
        write(&bin, "old");
        write(&sibling(&bin, "new"), "half a copy");
        let host = host(vec![health("0.0.9")]);
        let other = lock(bin.parent().unwrap()).unwrap();
        let failure = installer(&host, home.path(), true).install().unwrap_err();
        assert!(failure.error.contains("another install"), "{}", failure.error);
        assert_eq!(failure.to_json()["running"], true, "the state is reported with it");
        assert_eq!(
            (read(&bin), read(sibling(&bin, "new"))),
            ("old".into(), "half a copy".into())
        );
        assert!(host.calls_to("argus").is_empty(), "{:?}", host.calls());
        drop(other);
    }

    #[test]
    fn a_daemon_that_stays_is_not_taken_for_the_new_one() {
        let home = home();
        let bin = home.path().join(".local/bin/argus");
        write(&bin, "old");
        // Something that is not known as ours answers on the port, with the very same version.
        let host = host(vec![health(VERSION)]);
        host.answer("argus --version", says(VERSION));
        host.answer("lsof", vec![Output::new(0, "10\n", "")]);
        host.answer("ps", vec![Output::new(0, "/x/other\n", "")]);
        let failure = installer(&host, home.path(), false).install().unwrap_err();
        assert!(failure.error.contains("could not be stopped"), "{}", failure.error);
        assert!(failure.error.contains("pid 10"), "{}", failure.error);
        assert_eq!(read(&bin), "old");
        assert!(host.calls_to("terminate").is_empty() && host.calls_to("spawn").is_empty());
    }

    #[test]
    fn a_binary_that_does_not_run_changes_nothing() {
        let home = home();
        let bin = home.path().join(".local/bin/argus");
        write(&bin, "old");
        let host = host(vec![health("0.0.9")]);
        host.answer("argus.new", vec![Output::not_started("Bad CPU type in executable")]);
        host.answer("argus --version", says("0.0.9"));
        let failure = installer(&host, home.path(), true).install().unwrap_err();
        assert!(failure.error.contains("Bad CPU type"), "{}", failure.error);
        assert_eq!(read(&bin), "old");
        assert!(!sibling(&bin, "new").exists());
        assert!(host.calls_to("launchctl boot").is_empty() && host.calls_to("terminate").is_empty());
    }

    #[test]
    fn an_install_from_before_the_rename_is_taken_over() {
        let home = home();
        let bin = home.path().join(".local/bin");
        write(&bin.join("lge"), "lge");
        write(&home.path().join(".lge/daemon.json"), "{}");
        let args = ["/x/lge", "serve", "--port", "8788", "--workspace", "/w"].map(String::from);
        let old = home
            .path()
            .join(format!("Library/LaunchAgents/{LEGACY_LAUNCHD_LABEL}.plist"));
        write(
            &old,
            &plist_xml(LEGACY_LAUNCHD_LABEL, &args, home.path(), Path::new("/x/serve.log")),
        );
        let host = host([vec![None; 4], vec![health(VERSION)]].concat());
        host.answer("lge --version", vec![Output::new(0, "lge 0.0.21\n", "")]);
        // It started at login before, so it still does.
        let status = installer(&host, home.path(), false).install().unwrap();
        assert_eq!(
            (read(bin.join("argus")), read(bin.join("lge.prev"))),
            ("new".into(), "lge".into())
        );
        assert_eq!(std::fs::read_link(bin.join("lge")).unwrap(), Path::new("argus"));
        assert_eq!(host.calls_to("argus migrate"), ["argus migrate --port 8788"]);
        assert!(!old.exists() && status.installed);
        let plist = read(status.plist.unwrap());
        assert!(
            plist.contains("<string>8788</string>") && plist.contains("<string>/w</string>"),
            "{plist}"
        );
    }
}
