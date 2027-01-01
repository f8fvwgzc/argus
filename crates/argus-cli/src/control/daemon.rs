//! `argus daemon status|start|stop|restart|install|uninstall|logs`: the daemon (`argus
//! serve`) as a login item (a LaunchAgent) or as a background process.
//!
//! - **status**: the daemon's `/health` (running, version), the LaunchAgent (installed,
//!   loaded), the process id (from launchd, else from the port's listener).
//! - **start**: through launchd when the LaunchAgent is installed, else `argus serve` as a
//!   detached process (its own process group, the home folder as its folder, its output
//!   appended to the log).
//! - **stop**: boots the job out of launchd when it is loaded (`KeepAlive` would start a
//!   killed one again), then stops a daemon started without launchd, found by the process
//!   that listens on the port, but only when its command line is an `argus serve` or
//!   `lge serve`: another program on the port is left alone.
//! - **restart**: SIGTERM, then `launchctl kickstart` under launchd (`-k` when the old process
//!   does not end), else stop and start.
//! - **install**: writes the LaunchAgent (`RunAtLoad`, `KeepAlive`, absolute paths only:
//!   launchd expands neither `~` nor variables) and loads it; the agent of an install from
//!   before the rename (`dev.lge.daemon`) is booted out first, and deleted once this one is written.
//! - **uninstall**: boots the job out and deletes the LaunchAgent; a daemon that was running
//!   goes on running in the background until logout, so Codex keeps its proxy.
//!
//! The log is `serve.log` in the data folder (`~/.argus`, or `~/.lge` until `argus serve`
//! moved it: nothing is written into `~/.argus` before that, or the move would be refused). It
//! also says on which port the daemon started last, which is where these commands look for it.

use super::host::{write_atomic, Host, Output, System, LAUNCHCTL, LSOF, PS};
use super::{finish, Failure, Outcome};
use argus_core::names::{self, APP_BUNDLE_ID, LAUNCHD_LABEL, LEGACY_LAUNCHD_LABEL};
use serde::Serialize;
use serde_json::Value;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The daemon's port when nothing else says.
pub const DEFAULT_PORT: u16 = 8787;
/// What `argus serve`, and `lge serve` before it, logs at every start, right before its address.
pub const STARTED_AT: &str = "proxy and page on http://";
const POLL: Duration = Duration::from_millis(250);
/// How long a started daemon may take to answer (it may move `~/.lge` and open its databases first).
const START_WAIT: Duration = Duration::from_secs(30);
/// How long a daemon has to end by itself: as long as launchd gives its jobs before it kills them.
const STOP_WAIT: Duration = Duration::from_secs(20);
/// How long until one that was killed is gone.
const KILL_WAIT: Duration = Duration::from_secs(5);

#[derive(clap::Args)]
pub struct DaemonArgs {
    #[command(subcommand)]
    pub cmd: DaemonCmd,
    /// Print one JSON object on stdout (for the desktop app and scripts).
    #[arg(long, global = true)]
    pub json: bool,
    /// The daemon's port. Default: the port of ARGUS_DAEMON, else the installed LaunchAgent's, else
    /// that of its last start, else 8787.
    #[arg(long, global = true)]
    pub port: Option<u16>,
}

#[derive(clap::Subcommand)]
pub enum DaemonCmd {
    /// Whether the daemon answers, its version and process, and whether it starts at login.
    Status,
    /// Start the daemon: through launchd when the LaunchAgent is installed, else in the background.
    Start {
        /// A folder the daemon may index (repeatable). Default: any folder.
        #[arg(long = "workspace", value_name = "DIR")]
        workspaces: Vec<PathBuf>,
    },
    /// Stop the daemon (a daemon of another program on the port is left alone).
    Stop,
    /// Restart the daemon (through launchd when it runs there). Keeps the --workspace folders.
    Restart {
        #[arg(long = "workspace", value_name = "DIR")]
        workspaces: Vec<PathBuf>,
    },
    /// Start the daemon at login: install and load the LaunchAgent io.github.f8fvwgzc.argus.daemon.
    Install {
        /// A folder the daemon may index (repeatable). Default: those of the installed or running daemon.
        #[arg(long = "workspace", value_name = "DIR")]
        workspaces: Vec<PathBuf>,
    },
    /// Remove the LaunchAgent. A running daemon goes on running until logout.
    Uninstall,
    /// The last lines of the daemon's log.
    Logs {
        #[arg(long, default_value_t = 200)]
        lines: usize,
    },
}

/// Where the files are.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Places {
    pub home: PathBuf,
    /// The data folder as it is now (see [`names::data_dir`]).
    pub data: PathBuf,
    /// This `argus`, absolute: what the LaunchAgent and a background daemon run.
    pub binary: PathBuf,
}

impl Places {
    pub fn new(home: &Path, binary: &Path) -> Places {
        Places {
            home: home.to_path_buf(),
            data: names::data_dir(home),
            binary: binary.to_path_buf(),
        }
    }

    pub fn detect() -> Outcome<Places> {
        let home = super::home()?;
        let exe = std::env::current_exe().map_err(|e| Failure::new(format!("cannot find the argus binary: {e}")))?;
        let exe = exe.canonicalize().unwrap_or(exe);
        Ok(Places::new(&home, &exe))
    }

    pub fn plist(&self) -> PathBuf {
        self.home
            .join("Library/LaunchAgents")
            .join(format!("{LAUNCHD_LABEL}.plist"))
    }

    /// The LaunchAgent of an install from before the rename.
    pub fn legacy_plist(&self) -> PathBuf {
        self.home
            .join("Library/LaunchAgents")
            .join(format!("{LEGACY_LAUNCHD_LABEL}.plist"))
    }

    pub fn log(&self) -> PathBuf {
        self.data.join("serve.log")
    }

    /// The arguments after `serve` in the installed LaunchAgent (or the old one).
    pub fn installed_serve_args(&self) -> Option<Vec<String>> {
        [self.plist(), self.legacy_plist()].iter().find_map(|plist| {
            let args = program_arguments(&std::fs::read_to_string(plist).ok()?)?;
            let serve = args.iter().position(|a| a == "serve")?;
            Some(args[serve + 1..].to_vec())
        })
    }

    /// The port of the last start, by the log. A daemon that was started without a LaunchAgent and
    /// does not run now left no other trace of it.
    fn last_port(&self) -> Option<u16> {
        BufReader::new(File::open(self.log()).ok()?)
            .split(b'\n')
            .map_while(Result::ok)
            .filter_map(|line| started_port(&String::from_utf8_lossy(&line)))
            .last()
    }
}

/// The port in the line that `argus serve` or `lge serve` logs when it starts.
fn started_port(line: &str) -> Option<u16> {
    let (name, rest) = line.split_once(": ")?;
    let ours = [names::BIN, names::LEGACY_BIN].contains(&name);
    let address = rest.strip_prefix(STARTED_AT).filter(|_| ours)?;
    address.split_whitespace().next()?.rsplit_once(':')?.1.parse().ok()
}

/// The daemon's address.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub port: u16,
    pub url: String,
}

impl Target {
    pub fn local(port: u16) -> Target {
        Target {
            port,
            url: format!("http://127.0.0.1:{port}"),
        }
    }

    /// `--port`, else the address in ARGUS_DAEMON, else the port the daemon is `known` by, else 8787.
    pub fn resolve(port: Option<u16>, env: Option<&str>, known: impl FnOnce() -> Option<u16>) -> Target {
        if let Some(port) = port {
            return Target::local(port);
        }
        if let Some(url) = env.map(str::trim).filter(|u| !u.is_empty()) {
            let url = url.trim_end_matches('/').to_string();
            return Target {
                port: port_of_url(&url).unwrap_or(80),
                url,
            };
        }
        Target::local(known().unwrap_or(DEFAULT_PORT))
    }
}

/// The address of the daemon for a command that asks it something: the one it was `given`
/// (`--daemon` or ARGUS_DAEMON), else where one answers.
pub fn address(given: Option<&str>) -> String {
    let target = match Places::detect() {
        Ok(places) if given.is_none_or(|url| url.trim().is_empty()) => where_one_answers(&System, places),
        _ => Target::resolve(None, given, || None),
    };
    target.url
}

/// Where `argus daemon` looks for the daemon, but the usual port when an Argus answers only there: in
/// Docker, or in a terminal beside a login item that is stopped.
fn where_one_answers(host: &dyn Host, places: Places) -> Target {
    let found = Daemon::new(host, places, None, None).target;
    let usual = Target::local(DEFAULT_PORT);
    let answers = |at: &Target| host.health(&at.url).is_some_and(|health| health["name"] == names::BIN);
    if found != usual && !answers(&found) && answers(&usual) {
        return usual;
    }
    found
}

/// The port of `http://host:port/...`.
pub fn port_of_url(url: &str) -> Option<u16> {
    let rest = url.trim().split_once("://").map_or(url.trim(), |(_, rest)| rest);
    let authority = rest.split('/').next()?;
    authority.rsplit_once(':')?.1.parse().ok()
}

/// `argus daemon status` (and the other actions, with `message`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DaemonStatus {
    pub ok: bool,
    /// The LaunchAgent's file exists.
    pub installed: bool,
    pub label: String,
    pub plist: Option<String>,
    /// The daemon's job is loaded in launchd (under its label, or the old `dev.lge.daemon`).
    pub launchd: bool,
    /// Something answers `/health` at `url` with `"ok": true`.
    pub running: bool,
    pub pid: Option<u32>,
    pub url: String,
    /// From `/health` (a daemon from before 0.1.0 does not say).
    pub version: Option<String>,
    /// What the LaunchAgent runs when installed, else this binary.
    pub binary: String,
    pub log: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl DaemonStatus {
    pub fn with_message(mut self, message: impl Into<String>) -> DaemonStatus {
        self.message = Some(message.into());
        self
    }
}

/// `argus daemon logs`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct DaemonLogs {
    pub ok: bool,
    pub log: String,
    pub lines: Vec<String>,
}

/// A loaded launchd job.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Job {
    pid: Option<u32>,
}

/// The daemon at one address, on one machine.
pub struct Daemon<'a> {
    pub host: &'a dyn Host,
    pub places: Places,
    pub target: Target,
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

fn strings(words: &[&str]) -> Vec<String> {
    words.iter().map(|w| w.to_string()).collect()
}

impl<'a> Daemon<'a> {
    /// The address comes from `port`, else `env` (ARGUS_DAEMON), else the installed LaunchAgent, else
    /// the daemon's last start.
    pub fn new(host: &'a dyn Host, places: Places, port: Option<u16>, env: Option<&str>) -> Daemon<'a> {
        let runs_on = |port| {
            let daemon = Daemon {
                host,
                places: places.clone(),
                target: Target::local(port),
            };
            daemon.runs_here()
        };
        // One that was started in a terminal is not in the log. It has the usual port, mostly.
        let is_last = |port: &u16| *port == DEFAULT_PORT || runs_on(*port) || !runs_on(DEFAULT_PORT);
        let target = Target::resolve(port, env, || {
            let installed = places.installed_serve_args().and_then(|args| port_in(&args));
            installed.or_else(|| places.last_port().filter(is_last))
        });
        Daemon { host, places, target }
    }

    fn domain(&self) -> String {
        format!("gui/{}", self.host.uid())
    }

    fn service(&self, label: &str) -> String {
        format!("gui/{}/{label}", self.host.uid())
    }

    fn launchctl(&self, args: &[&str]) -> Output {
        self.host.run(LAUNCHCTL, &strings(args), None)
    }

    fn job(&self, label: &str) -> Option<Job> {
        let out = self.launchctl(&["print", &self.service(label)]);
        out.ok().then(|| Job {
            pid: launchd_pid(&out.stdout),
        })
    }

    /// The processes listening on the port.
    fn listening_pids(&self) -> Vec<u32> {
        let out = self.host.run(
            LSOF,
            &strings(&["-nP", "-t", &format!("-iTCP:{}", self.target.port), "-sTCP:LISTEN"]),
            None,
        );
        let mut pids: Vec<u32> = out.stdout.lines().filter_map(|l| l.trim().parse().ok()).collect();
        pids.dedup();
        pids
    }

    fn command_line(&self, pid: u32) -> Option<String> {
        let out = self
            .host
            .run(PS, &strings(&["-ww", "-o", "command=", "-p", &pid.to_string()]), None);
        Some(out.stdout.trim().to_string()).filter(|c| out.ok() && !c.is_empty())
    }

    /// The listeners on the port: those that are an `argus serve` (or `lge serve`), and the others.
    fn port_owners(&self) -> (Vec<u32>, Vec<(u32, String)>) {
        let mut ours = Vec::new();
        let mut others = Vec::new();
        for pid in self.listening_pids() {
            let command = self.command_line(pid).unwrap_or_default();
            if serve_args(&command).is_some() {
                ours.push(pid);
            } else {
                others.push((pid, command));
            }
        }
        (ours, others)
    }

    /// Whether the daemon of this home folder listens on the port: it has the data open. One without
    /// it belongs to another home folder.
    pub fn runs_here(&self) -> bool {
        let records = path_text(&self.places.data.join("usage.lbug"));
        self.port_owners().0.iter().any(|pid| {
            let args = ["-t", "-a", "-p", &pid.to_string(), &records];
            self.host.run(LSOF, &strings(&args), None).ok()
        })
    }

    /// The failure that names a program on the port that is not ours, when there is one.
    pub fn port_taken(&self) -> Option<Failure> {
        self.port_owners().1.first().map(|other| self.taken_by(other))
    }

    fn taken_by(&self, (pid, command): &(u32, String)) -> Failure {
        Failure::new(format!(
            "port {} is in use by another program (pid {pid}: {command}); quit it and try again, or use another port \
             with --port",
            self.target.port
        ))
    }

    /// The arguments after `serve` of the daemon listening on the port, if it is one of ours.
    fn running_serve_args(&self) -> Option<Vec<String>> {
        self.listening_pids()
            .into_iter()
            .find_map(|pid| self.command_line(pid).and_then(|c| serve_args(&c)))
    }

    /// The `--workspace` folders of the installed LaunchAgent, else of the running daemon.
    pub fn current_workspaces(&self) -> Vec<String> {
        self.places
            .installed_serve_args()
            .or_else(|| self.running_serve_args())
            .map(|args| workspaces_in(&args))
            .unwrap_or_default()
    }

    fn answers(&self) -> bool {
        is_running(self.host.health(&self.target.url).as_ref())
    }

    /// Poll every 250 ms until `done` holds or `limit` passed.
    fn wait_for(&self, limit: Duration, done: impl Fn(&Self) -> bool) -> bool {
        let tries = (limit.as_millis() / POLL.as_millis()).max(1);
        for _ in 0..tries {
            if done(self) {
                return true;
            }
            self.host.sleep(POLL);
        }
        done(self)
    }

    pub fn status(&self) -> DaemonStatus {
        let plist = self.places.plist();
        let installed = plist.is_file();
        let job = self.job(LAUNCHD_LABEL).or_else(|| self.job(LEGACY_LAUNCHD_LABEL));
        let health = self.host.health(&self.target.url);
        let running = is_running(health.as_ref());
        let version = health
            .as_ref()
            .and_then(|h| h.get("version"))
            .and_then(Value::as_str)
            .map(str::to_string);
        let pid = job
            .and_then(|j| j.pid)
            .or_else(|| running.then(|| self.listening_pids().first().copied()).flatten());
        let binary = installed
            .then(|| std::fs::read_to_string(&plist).ok())
            .flatten()
            .and_then(|xml| program_arguments(&xml))
            .and_then(|args| args.into_iter().next())
            .unwrap_or_else(|| path_text(&self.places.binary));
        DaemonStatus {
            ok: true,
            installed,
            label: LAUNCHD_LABEL.to_string(),
            plist: installed.then(|| path_text(&plist)),
            launchd: job.is_some(),
            running,
            pid,
            url: self.target.url.clone(),
            version,
            binary,
            log: path_text(&self.places.log()),
            message: None,
        }
    }

    /// Wait for the daemon to answer, then report `message`; an error with the log's path if it does not.
    fn until_running(&self, done: impl Fn(&Self) -> bool, message: String) -> Outcome<DaemonStatus> {
        if self.wait_for(START_WAIT, done) {
            return Ok(self.status().with_message(message));
        }
        let now = self.status();
        Err(Failure::new(format!(
            "Argus did not answer at {} within {} s; see {}",
            self.target.url,
            START_WAIT.as_secs(),
            self.places.log().display()
        ))
        .with_state(&now))
    }

    fn spawn(&self, workspaces: &[String]) -> Outcome<u32> {
        let log = self.places.log();
        if let Some(dir) = log.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Failure::new(format!("cannot create {}: {e}", dir.display())))?;
        }
        let args = serve_command(self.target.port, workspaces);
        self.host
            .spawn_detached(&self.places.binary, &args, &self.places.home, &log)
            .map_err(|e| Failure::new(format!("cannot start {}: {e}", self.places.binary.display())))
    }

    pub fn start(&self, workspaces: &[String]) -> Outcome<DaemonStatus> {
        let before = self.status();
        if before.running {
            return Ok(before.with_message(format!("Argus is already running at {}", self.target.url)));
        }
        let how = if before.installed {
            let out = if self.job(LAUNCHD_LABEL).is_some() {
                self.launchctl(&["kickstart", &self.service(LAUNCHD_LABEL)])
            } else {
                self.launchctl(&["bootstrap", &self.domain(), &path_text(&self.places.plist())])
            };
            if !out.ok() {
                return Err(
                    Failure::new(format!("launchctl could not start {LAUNCHD_LABEL}: {}", out.why()))
                        .with_state(&before),
                );
            }
            "through launchd"
        } else {
            if let Some((pid, command)) = self.listening_pids().first().map(|p| (*p, self.command_line(*p))) {
                return Err(Failure::new(format!(
                    "port {} is in use by another program (pid {pid}: {}) that does not answer as Argus; quit it and \
                     try again, or use another port with --port",
                    self.target.port,
                    command.unwrap_or_else(|| "unknown".into())
                ))
                .with_state(&before));
            }
            self.spawn(workspaces).map_err(|f| f.with_state(&before))?;
            "in the background"
        };
        self.until_running(|d| d.answers(), format!("Argus started {how} at {}", self.target.url))
    }

    /// Terminate our daemons listening on the port and wait until they are gone. Returns
    /// how many there were and the other programs on the port.
    fn stop_unmanaged(&self, before: &DaemonStatus) -> Outcome<(usize, Vec<(u32, String)>)> {
        let (ours, others) = self.port_owners();
        for pid in &ours {
            if let Err(e) = self.host.terminate(*pid) {
                // It may have ended on its own meanwhile.
                if self.listening_pids().contains(pid) {
                    return Err(Failure::new(format!("cannot stop pid {pid}: {e}")).with_state(before));
                }
            }
        }
        let left = |d: &Self| -> Vec<u32> {
            let now = d.listening_pids();
            ours.iter().copied().filter(|pid| now.contains(pid)).collect()
        };
        if !self.wait_for(STOP_WAIT, |d| left(d).is_empty()) {
            // Argus 0.9.0 could lose the thread that hears the signal. It went on answering, and no
            // update could take its place. The databases are left to their log, as at every end.
            for pid in left(self) {
                let _ = self.host.kill(pid);
            }
            if !self.wait_for(KILL_WAIT, |d| left(d).is_empty()) {
                let list: Vec<String> = ours.iter().map(u32::to_string).collect();
                return Err(Failure::new(format!(
                    "Argus (pid {}) did not stop within {} s",
                    list.join(", "),
                    (STOP_WAIT + KILL_WAIT).as_secs()
                ))
                .with_state(&self.status()));
            }
        }
        Ok((ours.len(), others))
    }

    pub fn stop(&self) -> Outcome<DaemonStatus> {
        let before = self.status();
        let mut booted = 0;
        for label in [LAUNCHD_LABEL, LEGACY_LAUNCHD_LABEL] {
            booted += usize::from(self.boot_out(label).map_err(|f| f.with_state(&before))?);
        }
        let (terminated, others) = self.stop_unmanaged(&before)?;
        let mut message = if booted + terminated == 0 {
            "Argus was not running".to_string()
        } else {
            "Argus stopped".to_string()
        };
        if let Some((pid, command)) = others.first() {
            message.push_str(&format!(
                "; port {} is used by another program (pid {pid}: {command}), which was left alone",
                self.target.port
            ));
        }
        Ok(self.status().with_message(message))
    }

    pub fn restart(&self, workspaces: &[String]) -> Outcome<DaemonStatus> {
        let before = self.status();
        for label in [LAUNCHD_LABEL, LEGACY_LAUNCHD_LABEL] {
            let Some(job) = self.job(label) else {
                continue;
            };
            // `kickstart -k` may kill at once. SIGTERM first: the daemon then ends the Codex runs
            // it started. Once the old process is gone, a plain kickstart starts the next one, or
            // leaves alone the one `KeepAlive` started meanwhile.
            let ended = job.pid.is_some_and(|old| {
                self.launchctl(&["kill", "SIGTERM", &self.service(label)]).ok()
                    && self.wait_for(STOP_WAIT, |d| d.job(label).and_then(|j| j.pid) != Some(old))
            });
            let service = self.service(label);
            let out = if ended {
                self.launchctl(&["kickstart", &service])
            } else {
                self.launchctl(&["kickstart", "-k", &service])
            };
            if !out.ok() {
                return Err(
                    Failure::new(format!("launchctl could not restart {label}: {}", out.why())).with_state(&before),
                );
            }
            // A new process, not the old one before it is gone.
            let old = job.pid;
            return self.until_running(
                |d| d.answers() && (old.is_none() || d.job(label).and_then(|j| j.pid).is_some_and(|p| Some(p) != old)),
                format!("Argus restarted through launchd ({label})"),
            );
        }
        // Nothing to stop first.
        if before.installed || (!before.running && self.listening_pids().is_empty()) {
            return self.start(workspaces);
        }
        // Without launchd: the running daemon's --workspace folders, unless others are given.
        let keep = if workspaces.is_empty() {
            self.running_serve_args()
                .map(|args| workspaces_in(&args))
                .unwrap_or_default()
        } else {
            workspaces.to_vec()
        };
        self.stop()?;
        let started = self.start(&keep)?;
        Ok(started.with_message(format!("Argus restarted in the background at {}", self.target.url)))
    }

    /// Take a job out of launchd, and whether it was there. It can still end after launchctl has
    /// answered, "Operation now in progress" at times, and launchd takes no new one in its place till then.
    fn boot_out(&self, label: &str) -> Outcome<bool> {
        if self.job(label).is_none() {
            return Ok(false);
        }
        let out = self.launchctl(&["bootout", &self.service(label)]);
        // launchd kills one that does not end by itself.
        if self.wait_for(STOP_WAIT + KILL_WAIT, |d| d.job(label).is_none()) {
            return Ok(true);
        }
        let why = if out.ok() { "it did not end".into() } else { out.why() };
        Err(Failure::new(format!("launchctl could not stop {label}: {why}")))
    }

    /// Delete the file of the LaunchAgent of an install from before the rename, and say so.
    fn delete_legacy_agent(&self) -> Outcome<Option<String>> {
        let plist = self.places.legacy_plist();
        if !plist.exists() {
            return Ok(None);
        }
        std::fs::remove_file(&plist).map_err(|e| Failure::new(format!("cannot delete {}: {e}", plist.display())))?;
        Ok(Some(format!("removed the old LaunchAgent {LEGACY_LAUNCHD_LABEL}")))
    }

    /// Start at login, and now. Without `workspaces` it keeps the ones it has.
    pub fn install(&self, workspaces: &[String]) -> Outcome<DaemonStatus> {
        if workspaces.is_empty() {
            return self.install_for(&self.current_workspaces());
        }
        self.install_for(workspaces)
    }

    /// The same for these folders; none allows any.
    fn install_for(&self, workspaces: &[String]) -> Outcome<DaemonStatus> {
        let before = self.status();
        if !cfg!(target_os = "macos") {
            return Err(Failure::new(
                "a LaunchAgent is for macOS; elsewhere run `argus serve` from your service manager or Docker",
            )
            .with_state(&before));
        }
        // The old agent's file stays until the new one is there: it is what starts Argus at login,
        // and what knows the port and the folders, when this fails.
        // launchd reads the file when the job is loaded: unload the one of an earlier install, too.
        for label in [LEGACY_LAUNCHD_LABEL, LAUNCHD_LABEL] {
            self.boot_out(label).map_err(|f| f.with_state(&before))?;
        }
        // A daemon started without launchd holds the port.
        let (_, others) = self.stop_unmanaged(&before)?;
        if let Some(other) = others.first() {
            return Err(self.taken_by(other).with_state(&self.status()));
        }
        let plist = self.places.plist();
        let log = self.places.log();
        let mut args = vec![path_text(&self.places.binary)];
        args.extend(serve_command(self.target.port, workspaces));
        let xml = plist_xml(LAUNCHD_LABEL, &args, &self.places.home, &log);
        let made = log
            .parent()
            .map_or(Ok(()), std::fs::create_dir_all)
            .and_then(|_| write_atomic(&plist, &xml, 0o644));
        if let Err(e) = made {
            return Err(Failure::new(format!("cannot write {}: {e}", plist.display())).with_state(&before));
        }
        let mut notes = vec![format!("Argus starts at login now ({LAUNCHD_LABEL})")];
        notes.extend(self.delete_legacy_agent().map_err(|f| f.with_state(&before))?);
        let out = self.launchctl(&["bootstrap", &self.domain(), &path_text(&plist)]);
        if !out.ok() {
            return Err(Failure::new(format!(
                "the LaunchAgent was written to {} but launchctl could not load it: {}",
                plist.display(),
                out.why()
            ))
            .with_state(&self.status()));
        }
        self.until_running(|d| d.answers(), notes.join("; "))
    }

    /// Start at login with exactly these folders; when launchd does not load it, it runs in the
    /// background until logout.
    pub fn install_or_run(&self, workspaces: &[String]) -> Outcome<DaemonStatus> {
        self.install_for(workspaces).or_else(|failed| {
            if self.job(LAUNCHD_LABEL).is_some() || self.runs_here() || self.spawn(workspaces).is_err() {
                return Err(failed);
            }
            self.until_running(
                |d| d.answers(),
                format!("Argus started in the background at {}", self.target.url),
            )
        })
    }

    pub fn uninstall(&self) -> Outcome<DaemonStatus> {
        let before = self.status();
        let mut notes = Vec::new();
        let was_running = before.running;
        self.boot_out(LAUNCHD_LABEL).map_err(|f| f.with_state(&before))?;
        let plist = self.places.plist();
        let args = self.places.installed_serve_args();
        if plist.exists() {
            std::fs::remove_file(&plist)
                .map_err(|e| Failure::new(format!("cannot delete {}: {e}", plist.display())).with_state(&before))?;
            notes.push(format!(
                "removed the LaunchAgent {LAUNCHD_LABEL}: Argus no longer starts at login"
            ));
        }
        self.boot_out(LEGACY_LAUNCHD_LABEL).map_err(|f| f.with_state(&before))?;
        notes.extend(self.delete_legacy_agent().map_err(|f| f.with_state(&before))?);
        if notes.is_empty() {
            notes.push("the LaunchAgent was not installed".to_string());
        }
        // Codex may send its requests here: keep a daemon that was running, until logout.
        if was_running && !self.answers() {
            self.wait_for(STOP_WAIT, |d| d.listening_pids().is_empty());
            let keep = args.map(|a| workspaces_in(&a)).unwrap_or_default();
            if self.spawn(&keep).is_ok() && self.wait_for(START_WAIT, |d| d.answers()) {
                notes.push("it goes on running in the background until logout".to_string());
            } else {
                notes.push(format!(
                    "it could not be started again in the background; see {}",
                    self.places.log().display()
                ));
            }
        }
        Ok(self.status().with_message(notes.join("; ")))
    }

    pub fn logs(&self, lines: usize) -> Outcome<DaemonLogs> {
        let log = self.places.log();
        let lines = match tail(&log, lines) {
            Ok(lines) => lines,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(Failure::new(format!("cannot read {}: {e}", log.display()))),
        };
        Ok(DaemonLogs {
            ok: true,
            log: path_text(&log),
            lines,
        })
    }
}

/// `/health` says `"ok": true`.
fn is_running(health: Option<&Value>) -> bool {
    health.and_then(|h| h.get("ok")).and_then(Value::as_bool) == Some(true)
}

/// The `pid = N` line of `launchctl print`; none while the job is loaded but not running.
fn launchd_pid(print: &str) -> Option<u32> {
    print
        .lines()
        .find_map(|l| l.trim().strip_prefix("pid = "))
        .and_then(|v| v.trim().parse().ok())
}

/// `serve --port N [--workspace DIR]...`
pub fn serve_command(port: u16, workspaces: &[String]) -> Vec<String> {
    let mut args = strings(&["serve", "--port", &port.to_string()]);
    for dir in workspaces {
        args.push("--workspace".into());
        args.push(dir.clone());
    }
    args
}

/// Whether a word of a command line is our program: `argus` or `lge`, by any path, or a
/// copy named after a version (`lge-0.0.1`).
pub fn is_our_program(word: &str) -> bool {
    let name = Path::new(word).file_name().and_then(|n| n.to_str()).unwrap_or_default();
    [names::BIN, names::LEGACY_BIN].iter().any(|bin| {
        name == *bin
            || name
                .strip_prefix(bin)
                .and_then(|rest| rest.strip_prefix('-'))
                .is_some_and(|v| v.starts_with(|c: char| c.is_ascii_digit()))
    })
}

/// The arguments after `serve` when `command` (as `ps` prints it) runs `argus serve` or
/// `lge serve`; `None` for anything else. `ps` puts a space between the arguments and shows none
/// in them: a value, such as a folder's path, goes on until the next option.
pub fn serve_args(command: &str) -> Option<Vec<String>> {
    let words: Vec<&str> = command.trim().split(' ').collect();
    let program = words.iter().position(|w| is_our_program(w))?;
    let serve = program + 1 + words[program + 1..].iter().position(|w| *w == "serve")?;
    let mut args: Vec<String> = Vec::new();
    for word in &words[serve + 1..] {
        match args.last_mut() {
            Some(value) if !value.starts_with("--") && !word.starts_with("--") => {
                value.push(' ');
                value.push_str(word);
            }
            _ => args.push(word.to_string()),
        }
    }
    Some(args)
}

/// The `--workspace` values in `serve` arguments.
pub fn workspaces_in(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let mut words = args.iter();
    while let Some(word) = words.next() {
        if word == "--workspace" {
            if let Some(dir) = words.next() {
                out.push(dir.clone());
            }
        } else if let Some(dir) = word.strip_prefix("--workspace=") {
            out.push(dir.to_string());
        }
    }
    out
}

/// The `--port` value in program arguments.
fn port_in(args: &[String]) -> Option<u16> {
    let mut words = args.iter();
    while let Some(word) = words.next() {
        if word == "--port" {
            return words.next().and_then(|p| p.parse().ok());
        }
        if let Some(p) = word.strip_prefix("--port=") {
            return p.parse().ok();
        }
    }
    None
}

fn xml_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn xml_unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&amp;", "&")
}

/// The LaunchAgent: `args` (absolute program first), the home folder as working folder,
/// started at login and kept alive, stdout and stderr appended to `log`. It names the desktop app
/// it belongs to: without that, macOS lists it in Login Items under the name of whoever signed it.
/// macOS goes by it only when one Developer ID signed both; with an ad hoc signature it does nothing.
pub fn plist_xml(label: &str, args: &[String], home: &Path, log: &Path) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
         <plist version=\"1.0\">\n<dict>\n",
    );
    let string = |key: &str, value: &str| format!("  <key>{key}</key>\n  <string>{}</string>\n", xml_escape(value));
    xml.push_str(&string("Label", label));
    xml.push_str(&string("AssociatedBundleIdentifiers", APP_BUNDLE_ID));
    xml.push_str("  <key>ProgramArguments</key>\n  <array>\n");
    for arg in args {
        xml.push_str(&format!("    <string>{}</string>\n", xml_escape(arg)));
    }
    xml.push_str("  </array>\n");
    xml.push_str(&string("WorkingDirectory", &path_text(home)));
    xml.push_str("  <key>RunAtLoad</key>\n  <true/>\n  <key>KeepAlive</key>\n  <true/>\n");
    xml.push_str(&string("StandardOutPath", &path_text(log)));
    xml.push_str(&string("StandardErrorPath", &path_text(log)));
    xml.push_str("</dict>\n</plist>\n");
    xml
}

/// The `ProgramArguments` of a LaunchAgent written by [`plist_xml`] or the install script.
pub fn program_arguments(xml: &str) -> Option<Vec<String>> {
    let after = &xml[xml.find("<key>ProgramArguments</key>")?..];
    let open = after.find("<array>")? + "<array>".len();
    let close = after.find("</array>")?;
    let mut body = after.get(open..close)?;
    let mut args = Vec::new();
    while let Some(start) = body.find("<string>") {
        let rest = &body[start + "<string>".len()..];
        let end = rest.find("</string>")?;
        args.push(xml_unescape(&rest[..end]));
        body = &rest[end..];
    }
    Some(args)
}

/// The last `n` lines of a file, read from its end.
pub fn tail(path: &Path, n: usize) -> std::io::Result<Vec<String>> {
    const BLOCK: u64 = 64 * 1024;
    const MOST: usize = 16 * 1024 * 1024;
    let mut file = std::fs::File::open(path)?;
    let mut start = file.metadata()?.len();
    let mut buf: Vec<u8> = Vec::new();
    while start > 0 {
        let from = start.saturating_sub(BLOCK);
        let mut chunk = vec![0; (start - from) as usize];
        file.seek(SeekFrom::Start(from))?;
        file.read_exact(&mut chunk)?;
        chunk.extend_from_slice(&buf);
        buf = chunk;
        start = from;
        if buf.iter().filter(|b| **b == b'\n').count() > n || buf.len() > MOST {
            break;
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let mut lines: Vec<&str> = text.lines().collect();
    if start > 0 && !lines.is_empty() {
        // The first line was cut by the read.
        lines.remove(0);
    }
    let skip = lines.len().saturating_sub(n);
    Ok(lines[skip..].iter().map(|l| l.to_string()).collect())
}

/// For a person.
pub fn render_status(s: &DaemonStatus) -> String {
    let mut out = String::new();
    if let Some(message) = &s.message {
        out.push_str(message);
        out.push('\n');
    }
    if s.running {
        out.push_str(&format!(
            "Argus is running at {} (version {}{}{})\n",
            s.url,
            s.version.as_deref().unwrap_or("unknown: from before 0.1.0"),
            s.pid.map(|p| format!(", pid {p}")).unwrap_or_default(),
            if s.launchd { ", under launchd" } else { "" }
        ));
    } else {
        out.push_str(&format!("Argus is not running at {}\n", s.url));
    }
    match &s.plist {
        Some(plist) => out.push_str(&format!(
            "Starts at login: yes ({}, {})\n",
            plist,
            if s.launchd { "loaded" } else { "not loaded" }
        )),
        None => out.push_str("Starts at login: no (argus daemon install)\n"),
    }
    out.push_str(&format!("Binary: {}\nLog: {}\n", s.binary, s.log));
    out
}

/// The `--workspace` folders as absolute paths.
pub fn absolute(dirs: &[PathBuf]) -> Vec<String> {
    let cwd = std::env::current_dir().unwrap_or_default();
    dirs.iter()
        .map(|d| path_text(&d.canonicalize().unwrap_or_else(|_| cwd.join(d))))
        .collect()
}

/// `argus daemon ...`.
pub fn run(args: &DaemonArgs) -> anyhow::Result<()> {
    let places = match Places::detect() {
        Ok(places) => places,
        Err(failure) => return finish::<DaemonStatus>(args.json, Err(failure), render_status),
    };
    let env = std::env::var("ARGUS_DAEMON").ok();
    let daemon = Daemon::new(&System, places, args.port, env.as_deref());
    match &args.cmd {
        DaemonCmd::Status => finish(args.json, Ok(daemon.status()), render_status),
        DaemonCmd::Start { workspaces } => finish(args.json, daemon.start(&absolute(workspaces)), render_status),
        DaemonCmd::Stop => finish(args.json, daemon.stop(), render_status),
        DaemonCmd::Restart { workspaces } => finish(args.json, daemon.restart(&absolute(workspaces)), render_status),
        DaemonCmd::Install { workspaces } => finish(args.json, daemon.install(&absolute(workspaces)), render_status),
        DaemonCmd::Uninstall => finish(args.json, daemon.uninstall(), render_status),
        DaemonCmd::Logs { lines } => finish(args.json, daemon.logs(*lines), |l| {
            if l.lines.is_empty() {
                format!("{} is empty or missing", l.log)
            } else {
                l.lines.join("\n")
            }
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::super::host::fake::FakeHost;
    use super::*;
    use serde_json::json;

    fn places(home: &Path) -> Places {
        Places::new(home, Path::new("/opt/argus/bin/argus"))
    }

    fn health(version: &str) -> Option<Value> {
        Some(json!({"ok": true, "name": "argus", "version": version, "api": "/argus/api"}))
    }

    fn print(pid: Option<u32>) -> Output {
        let pid = pid.map(|p| format!("\tpid = {p}\n")).unwrap_or_default();
        Output::new(
            0,
            &format!("gui/501/x = {{\n\tactive count = 1\n{pid}\tstate = running\n}}\n"),
            "",
        )
    }

    fn missing() -> Output {
        Output::new(113, "", "Could not find service")
    }

    #[test]
    fn the_target_comes_from_the_flag_then_the_environment_then_the_agent() {
        assert_eq!(
            Target::resolve(Some(9000), Some("http://127.0.0.1:8888"), || Some(8789)),
            Target::local(9000)
        );
        assert_eq!(
            Target::resolve(None, Some("http://localhost:8888/"), || Some(8789)),
            Target {
                port: 8888,
                url: "http://localhost:8888".into()
            }
        );
        assert_eq!(Target::resolve(None, Some(" "), || Some(8789)), Target::local(8789));
        assert_eq!(Target::resolve(None, None, || None), Target::local(8787));
        assert_eq!(port_of_url("http://[::1]:8790/x"), Some(8790));
        assert_eq!(port_of_url("http://127.0.0.1"), None);
    }

    #[test]
    fn without_an_agent_the_last_start_names_the_port() {
        let home = tempfile::tempdir().unwrap();
        let host = FakeHost::new();
        let port = |port, env| Daemon::new(&host, places(home.path()), port, env).target.port;
        assert_eq!(port(None, None), 8787, "there is no log yet");
        // An install from before the rename, whose data has not moved.
        std::fs::create_dir_all(home.path().join(".lge")).unwrap();
        let mut log = b"lge: proxy and page on http://127.0.0.1:8788  (data in /u/.lge)\n".to_vec();
        log.extend(b"lge: point Codex at it: add  openai_base_url = \"http://127.0.0.1:1/v1\"\n\xff\n");
        std::fs::write(home.path().join(".lge/serve.log"), &log).unwrap();
        assert_eq!(port(None, None), 8788);
        assert_eq!(port(None, Some("http://127.0.0.1:8888")), 8888);
        assert_eq!(port(Some(9000), None), 9000);
        log.extend(b"argus: proxy and page on http://127.0.0.1:8790  (data in /u/.argus)\n");
        log.extend(b"codex: proxy and page on http://127.0.0.1:2\nproxy and page on http://127.0.0.1:3\n");
        log.extend(b"argus: POST /v1/responses: proxy and page on http://127.0.0.1:4\nargus: proxy and pa");
        std::fs::write(home.path().join(".lge/serve.log"), &log).unwrap();
        assert_eq!(port(None, None), 8790);
        let p = places(home.path());
        std::fs::create_dir_all(p.plist().parent().unwrap()).unwrap();
        let args = strings(&["/x/argus", "serve", "--port", "8791"]);
        std::fs::write(p.plist(), plist_xml(LAUNCHD_LABEL, &args, home.path(), &p.log())).unwrap();
        assert_eq!(port(None, None), 8791, "launchd starts it there");
    }

    #[test]
    fn one_that_was_started_in_a_terminal_is_found_on_the_usual_port() {
        let home = tempfile::tempdir().unwrap();
        let log = places(home.path()).log();
        std::fs::create_dir_all(log.parent().unwrap()).unwrap();
        std::fs::write(
            &log,
            "argus: proxy and page on http://127.0.0.1:8788  (data in /u/.argus)\n",
        )
        .unwrap();
        for (runs_on, command, has_the_data, port) in [
            (vec![8787], "/x/argus serve", true, 8787),
            // That of another home folder.
            (vec![8787], "/x/argus serve", false, 8788),
            (vec![8787], "/x/headroom proxy", false, 8788),
            (vec![8787, 8788], "/x/argus serve", true, 8788),
            (vec![], "", false, 8788),
        ] {
            let host = FakeHost::new();
            if has_the_data {
                host.answer("lsof -t", vec![Output::new(0, "10\n", "")]);
            }
            for port in &runs_on {
                let question = format!("lsof -nP -t -iTCP:{port} -sTCP:LISTEN");
                host.answer(&question, vec![Output::new(0, "10\n", "")]);
            }
            host.answer("ps", vec![Output::new(0, command, "")]);
            let daemon = Daemon::new(&host, places(home.path()), None, None);
            assert_eq!(daemon.target.port, port, "{runs_on:?} {command}");
        }
    }

    #[test]
    fn a_command_asks_the_usual_port_when_an_argus_answers_only_there() {
        let home = tempfile::tempdir().unwrap();
        let p = places(home.path());
        std::fs::create_dir_all(p.plist().parent().unwrap()).unwrap();
        let args = strings(&["/x/argus", "serve", "--port", "8791"]);
        std::fs::write(p.plist(), plist_xml(LAUNCHD_LABEL, &args, home.path(), &p.log())).unwrap();
        let other = || Some(json!({"ok": true}));
        // What answers on the port of the login item, and then on the usual one.
        for (answers, port) in [
            (vec![health("0.5.4")], 8791),
            (vec![None, health("0.5.4")], 8787),
            (vec![other(), health("0.5.4")], 8787),
            (vec![None, other()], 8791),
            (vec![None, None], 8791),
        ] {
            let host = FakeHost::new();
            host.healths(answers.clone());
            assert_eq!(where_one_answers(&host, p.clone()), Target::local(port), "{answers:?}");
        }
        // Nothing is asked where only the usual port is known.
        let empty = tempfile::tempdir().unwrap();
        let host = FakeHost::new();
        host.healths(vec![other(), other()]);
        assert_eq!(where_one_answers(&host, places(empty.path())), Target::local(8787));
        assert_eq!(host.health.borrow().len(), 2);
    }

    #[test]
    fn only_an_argus_or_lge_serve_is_ours() {
        assert_eq!(
            serve_args("/Users/me/.local/bin/argus serve --port 8787 --workspace /w"),
            Some(strings(&["--port", "8787", "--workspace", "/w"]))
        );
        assert_eq!(
            serve_args("/home/me/.local/bin/lge serve --workspace /My  Projects/kü x --port 8787 --workspace /y\n"),
            Some(strings(&[
                "--workspace",
                "/My  Projects/kü x",
                "--port",
                "8787",
                "--workspace",
                "/y"
            ]))
        );
        assert_eq!(serve_args("lge serve"), Some(vec![]));
        assert_eq!(serve_args("/x/target/release/argus --repo /r serve"), Some(vec![]));
        assert_eq!(
            serve_args("/Users/me/.local/bin/lge-0.0.1 serve --port 8787").map(|a| a.len()),
            Some(2)
        );
        for other in [
            "",
            "python3 -m http.server 8787",
            "/usr/bin/argus-desktop serve",
            "/x/argus mcp",
            "node serve.js argus",
            "/x/lgex serve",
        ] {
            assert_eq!(serve_args(other), None, "{other}");
        }
        assert_eq!(
            workspaces_in(&strings(&[
                "--port",
                "1",
                "--workspace",
                "/a",
                "--workspace=/b",
                "--workspace"
            ])),
            strings(&["/a", "/b"])
        );
        assert_eq!(port_in(&strings(&["serve", "--port=8790"])), Some(8790));
    }

    #[test]
    fn the_plist_has_absolute_arguments_and_reads_back() {
        let args = strings(&["/opt/a&b/argus", "serve", "--port", "8787", "--workspace", "/w/<x>"]);
        let xml = plist_xml(
            LAUNCHD_LABEL,
            &args,
            Path::new("/Users/me"),
            Path::new("/Users/me/.argus/serve.log"),
        );
        assert!(xml.contains("<key>AssociatedBundleIdentifiers</key>\n  <string>io.github.f8fvwgzc.argus</string>"));
        assert!(xml.contains("<key>RunAtLoad</key>\n  <true/>"));
        assert!(xml.contains("<key>KeepAlive</key>\n  <true/>"));
        assert!(xml.contains("<key>WorkingDirectory</key>\n  <string>/Users/me</string>"));
        assert!(xml.contains("<key>StandardErrorPath</key>\n  <string>/Users/me/.argus/serve.log</string>"));
        assert!(xml.contains("<string>/opt/a&amp;b/argus</string>"));
        assert_eq!(program_arguments(&xml), Some(args));
        // The form the install script wrote before 0.1.0.
        let old = "<plist version=\"1.0\"><dict>\n  <key>Label</key><string>dev.lge.daemon</string>\n  \
                   <key>ProgramArguments</key><array>\n    <string>/Users/me/.local/bin/lge</string>\n    \
                   <string>serve</string>\n    <string>--port</string>\n    <string>8788</string>\n  </array>\n";
        assert_eq!(port_in(&program_arguments(old).unwrap()), Some(8788));
    }

    #[test]
    fn the_log_tail_reads_only_the_last_lines() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("serve.log");
        let text: String = (0..20_000).map(|i| format!("line {i}\n")).collect();
        std::fs::write(&log, text).unwrap();
        assert_eq!(
            tail(&log, 3).unwrap(),
            strings(&["line 19997", "line 19998", "line 19999"])
        );
        assert_eq!(tail(&log, 0).unwrap(), Vec::<String>::new());
        std::fs::write(&log, "a\nb").unwrap();
        assert_eq!(tail(&log, 5).unwrap(), strings(&["a", "b"]));
        let host = FakeHost::new();
        let d = Daemon::new(&host, places(dir.path()), None, None);
        assert!(d.logs(5).unwrap().lines.is_empty(), "no log yet is no error");
    }

    #[test]
    fn status_reports_launchd_the_pid_and_the_version() {
        let home = tempfile::tempdir().unwrap();
        let host = FakeHost::new();
        host.answer("launchctl print", vec![print(Some(777))]);
        host.healths(vec![health("0.1.0")]);
        let d = Daemon::new(&host, places(home.path()), None, None);
        let s = d.status();
        assert!(s.running && s.launchd && !s.installed);
        assert_eq!((s.pid, s.version.as_deref()), (Some(777), Some("0.1.0")));
        assert_eq!(s.url, "http://127.0.0.1:8787");
        assert_eq!(s.binary, "/opt/argus/bin/argus");
        assert_eq!(s.log, home.path().join(".argus/serve.log").to_string_lossy());
        let v = serde_json::to_value(&s).unwrap();
        let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(
            keys,
            [
                "ok",
                "installed",
                "label",
                "plist",
                "launchd",
                "running",
                "pid",
                "url",
                "version",
                "binary",
                "log"
            ]
        );
        assert!(host
            .calls()
            .iter()
            .all(|c| !c.contains("bootout") && !c.contains("kickstart")));
    }

    #[test]
    fn start_without_the_agent_spawns_serve_and_waits_for_health() {
        let home = tempfile::tempdir().unwrap();
        // An old data folder that was not moved: the log goes there, nothing into ~/.argus.
        std::fs::create_dir_all(home.path().join(".lge")).unwrap();
        let host = FakeHost::new();
        host.healths(vec![None, None, None, health("0.1.0")]);
        let d = Daemon::new(&host, places(home.path()), Some(8790), None);
        let s = d.start(&strings(&["/w"])).unwrap();
        assert!(s.running, "{s:?}");
        assert_eq!(
            host.calls_to("spawn"),
            ["spawn /opt/argus/bin/argus serve --port 8790 --workspace /w"]
        );
        assert!(host.calls_to("launchctl bootstrap").is_empty());
        assert!(!home.path().join(".argus").exists());
        assert!(s.message.unwrap().contains("in the background"));
    }

    #[test]
    fn start_refuses_a_port_held_by_another_program() {
        let home = tempfile::tempdir().unwrap();
        let host = FakeHost::new();
        host.answer("lsof", vec![Output::new(0, "999\n", "")]);
        host.answer("ps", vec![Output::new(0, "python3 -m http.server 8787\n", "")]);
        let d = Daemon::new(&host, places(home.path()), None, None);
        let f = d.start(&[]).unwrap_err();
        assert!(
            f.error.contains("pid 999") && f.error.contains("http.server"),
            "{}",
            f.error
        );
        assert_eq!(f.to_json()["installed"], false);
        assert!(host.calls_to("spawn").is_empty());
    }

    #[test]
    fn start_with_the_agent_bootstraps_it() {
        let home = tempfile::tempdir().unwrap();
        let p = places(home.path());
        std::fs::create_dir_all(p.plist().parent().unwrap()).unwrap();
        let xml = plist_xml(
            LAUNCHD_LABEL,
            &strings(&["/opt/argus/bin/argus", "serve", "--port", "8791"]),
            home.path(),
            &p.log(),
        );
        std::fs::write(p.plist(), xml).unwrap();
        let host = FakeHost::new();
        host.healths(vec![None, health("0.1.0")]);
        let d = Daemon::new(&host, p.clone(), None, None);
        assert_eq!(d.target.port, 8791, "the installed agent's port");
        d.start(&[]).unwrap();
        assert_eq!(
            host.calls_to("launchctl bootstrap"),
            [format!("launchctl bootstrap gui/501 {}", p.plist().display())]
        );
        assert!(host.calls_to("spawn").is_empty());
    }

    #[test]
    fn stop_boots_out_launchd_and_terminates_only_our_daemon() {
        let home = tempfile::tempdir().unwrap();
        let host = FakeHost::new();
        // Loaded under the new label (print answers twice: status, then the check), then gone.
        host.answer("launchctl print", vec![print(Some(10)), print(Some(10)), missing()]);
        host.answer("lsof", vec![Output::new(0, "10\n20\n", ""), Output::new(0, "20\n", "")]);
        host.answer(
            "ps",
            vec![
                Output::new(0, "/opt/argus/bin/argus serve --port 8787\n", ""),
                Output::new(0, "nginx: master process\n", ""),
            ],
        );
        host.healths(vec![health("0.1.0"), None]);
        let d = Daemon::new(&host, places(home.path()), None, None);
        let s = d.stop().unwrap();
        assert_eq!(
            host.calls_to("launchctl bootout"),
            [format!("launchctl bootout gui/501/{LAUNCHD_LABEL}")]
        );
        assert_eq!(host.calls_to("terminate"), ["terminate 10"]);
        assert!(host.calls_to("kill").is_empty(), "it ended by itself");
        let message = s.message.unwrap();
        assert!(message.starts_with("Argus stopped"), "{message}");
        assert!(message.contains("nginx"), "{message}");
    }

    #[test]
    fn a_daemon_that_does_not_end_when_it_is_asked_to_is_killed_and_no_other_program_is() {
        let home = tempfile::tempdir().unwrap();
        let host = FakeHost::new();
        // It goes on listening and answering, as 0.9.0 did without the thread that hears the signal.
        host.answer("lsof", vec![Output::new(0, "10\n20\n", "")]);
        host.answer(
            "ps",
            vec![
                Output::new(0, "/opt/argus/bin/argus serve --port 8787\n", ""),
                Output::new(0, "nginx: master process\n", ""),
            ],
        );
        host.healths(vec![health("0.9.0")]);
        let stopped = Daemon::new(&host, places(home.path()), None, None).stop().unwrap();
        assert!(stopped.message.unwrap().starts_with("Argus stopped"));
        assert_eq!(host.calls_to("terminate"), ["terminate 10"]);
        assert_eq!(host.calls_to("kill"), ["kill 10"]);
        // It had its time before.
        let calls = host.calls();
        let asked = calls.iter().position(|call| call == "terminate 10").unwrap();
        let killed = calls.iter().position(|call| call == "kill 10").unwrap();
        let looked = calls[asked..killed].iter().filter(|call| call.starts_with("lsof"));
        assert!(looked.count() as u128 >= STOP_WAIT.as_millis() / POLL.as_millis());
    }

    #[test]
    fn a_job_that_has_not_ended_yet_is_waited_for() {
        let home = tempfile::tempdir().unwrap();
        let slow = "Boot-out failed: 36: Operation now in progress";
        for ends in [true, false] {
            let host = FakeHost::new();
            let mut answers = vec![print(Some(10)); 5];
            answers.extend(ends.then(missing));
            host.answer("launchctl print", answers);
            host.answer("launchctl bootout", vec![Output::new(36, "", slow)]);
            let stopped = Daemon::new(&host, places(home.path()), None, None).stop();
            assert_eq!(stopped.is_ok(), ends);
            if let Err(failure) = stopped {
                assert!(failure.error.contains(slow), "{}", failure.error);
            }
            assert_eq!(host.calls_to("launchctl bootout").len(), 1);
        }
    }

    #[test]
    fn stop_when_nothing_runs_says_so() {
        let home = tempfile::tempdir().unwrap();
        let host = FakeHost::new();
        let d = Daemon::new(&host, places(home.path()), None, None);
        assert_eq!(d.stop().unwrap().message.as_deref(), Some("Argus was not running"));
        assert!(host.calls_to("terminate").is_empty() && host.calls_to("launchctl bootout").is_empty());
    }

    #[test]
    fn restart_under_launchd_ends_the_old_process_first_and_waits_for_a_new_one() {
        let home = tempfile::tempdir().unwrap();
        let host = FakeHost::new();
        host.answer(
            "launchctl print",
            vec![
                print(Some(10)),
                print(Some(10)),
                print(Some(10)),
                print(None),
                print(Some(11)),
            ],
        );
        host.healths(vec![health("0.1.0")]);
        let d = Daemon::new(&host, places(home.path()), None, None);
        let s = d.restart(&[]).unwrap();
        assert_eq!(
            host.calls_to("launchctl ki"),
            [
                format!("launchctl kill SIGTERM gui/501/{LAUNCHD_LABEL}"),
                format!("launchctl kickstart gui/501/{LAUNCHD_LABEL}")
            ]
        );
        assert_eq!(s.pid, Some(11));
    }

    #[test]
    fn restart_under_launchd_kills_a_process_that_does_not_take_the_signal() {
        let home = tempfile::tempdir().unwrap();
        let host = FakeHost::new();
        host.answer(
            "launchctl print",
            vec![print(Some(10)), print(Some(10)), print(Some(11))],
        );
        host.answer("launchctl kill", vec![Output::new(1, "", "not permitted")]);
        host.healths(vec![health("0.1.0")]);
        let d = Daemon::new(&host, places(home.path()), None, None);
        let s = d.restart(&[]).unwrap();
        assert_eq!(
            host.calls_to("launchctl kickstart"),
            [format!("launchctl kickstart -k gui/501/{LAUNCHD_LABEL}")]
        );
        assert_eq!(s.pid, Some(11));
    }

    #[test]
    fn restart_without_launchd_keeps_the_workspace_folders() {
        let home = tempfile::tempdir().unwrap();
        let host = FakeHost::new();
        // Listening: for the first status, the folders to keep, stop's status and its search; then free.
        let listening = Output::new(0, "10\n", "");
        host.answer(
            "lsof",
            vec![
                listening.clone(),
                listening.clone(),
                listening.clone(),
                listening,
                Output::new(1, "", ""),
            ],
        );
        host.answer(
            "ps",
            vec![Output::new(
                0,
                "/opt/argus/bin/argus serve --port 8787 --workspace /w\n",
                "",
            )],
        );
        host.healths(vec![health("0.1.0"), health("0.1.0"), None, None, health("0.1.1")]);
        let d = Daemon::new(&host, places(home.path()), None, None);
        let s = d.restart(&[]).unwrap();
        assert_eq!(host.calls_to("terminate"), ["terminate 10"]);
        assert_eq!(
            host.calls_to("spawn"),
            ["spawn /opt/argus/bin/argus serve --port 8787 --workspace /w"]
        );
        assert_eq!(s.version.as_deref(), Some("0.1.1"));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn install_removes_the_old_agent_writes_the_plist_and_loads_it() {
        let home = tempfile::tempdir().unwrap();
        let p = places(home.path());
        std::fs::create_dir_all(p.legacy_plist().parent().unwrap()).unwrap();
        std::fs::write(
            p.legacy_plist(),
            plist_xml(
                LEGACY_LAUNCHD_LABEL,
                &strings(&["/u/.local/bin/lge", "serve", "--port", "8787", "--workspace", "/old"]),
                home.path(),
                Path::new("/u/.lge/serve.log"),
            ),
        )
        .unwrap();
        let host = FakeHost::new();
        // dev.lge.daemon is loaded until it is booted out; the new job appears once bootstrapped.
        host.answer(
            &format!("launchctl print gui/501/{LEGACY_LAUNCHD_LABEL}"),
            vec![print(Some(5)), print(Some(5)), missing()],
        );
        host.answer(
            &format!("launchctl print gui/501/{LAUNCHD_LABEL}"),
            vec![missing(), missing(), print(Some(6))],
        );
        host.healths(vec![None, health("0.1.0")]);
        let d = Daemon::new(&host, p.clone(), None, None);
        let s = d.install(&[]).unwrap();
        assert!(!p.legacy_plist().exists());
        let xml = std::fs::read_to_string(p.plist()).unwrap();
        assert_eq!(
            program_arguments(&xml).unwrap(),
            strings(&["/opt/argus/bin/argus", "serve", "--port", "8787", "--workspace", "/old"])
        );
        assert!(xml.contains(&p.log().to_string_lossy().to_string()));
        assert_eq!(
            host.calls_to("launchctl bootout"),
            [format!("launchctl bootout gui/501/{LEGACY_LAUNCHD_LABEL}")]
        );
        assert_eq!(
            host.calls_to("launchctl bootstrap"),
            [format!("launchctl bootstrap gui/501 {}", p.plist().display())]
        );
        let message = s.message.unwrap();
        assert!(
            message.contains("starts at login") && message.contains(LEGACY_LAUNCHD_LABEL),
            "{message}"
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn the_old_agent_stays_when_the_port_is_taken() {
        let home = tempfile::tempdir().unwrap();
        let p = places(home.path());
        std::fs::create_dir_all(p.legacy_plist().parent().unwrap()).unwrap();
        let args = strings(&["/u/.local/bin/lge", "serve", "--port", "8788", "--workspace", "/w"]);
        let xml = plist_xml(LEGACY_LAUNCHD_LABEL, &args, home.path(), &p.log());
        std::fs::write(p.legacy_plist(), &xml).unwrap();
        let host = FakeHost::new();
        host.answer("launchctl print", vec![missing()]);
        host.healths(vec![None]);
        host.answer("lsof", vec![Output::new(0, "10\n", "")]);
        host.answer("ps", vec![Output::new(0, "/x/other\n", "")]);
        let d = Daemon::new(&host, p.clone(), None, None);
        let failure = d.install(&[]).unwrap_err();
        assert!(
            failure.error.contains("port 8788 is in use by another program"),
            "{}",
            failure.error
        );
        assert_eq!(std::fs::read_to_string(p.legacy_plist()).unwrap(), xml);
        assert!(!p.plist().exists());
    }

    #[test]
    fn uninstall_removes_the_agent_and_keeps_a_running_daemon() {
        let home = tempfile::tempdir().unwrap();
        let p = places(home.path());
        std::fs::create_dir_all(p.plist().parent().unwrap()).unwrap();
        std::fs::write(
            p.plist(),
            plist_xml(
                LAUNCHD_LABEL,
                &strings(&["/opt/argus/bin/argus", "serve", "--port", "8787"]),
                home.path(),
                &p.log(),
            ),
        )
        .unwrap();
        let host = FakeHost::new();
        host.answer("launchctl print", vec![print(Some(5)), print(Some(5)), missing()]);
        host.healths(vec![health("0.1.0"), None, health("0.1.0")]);
        let d = Daemon::new(&host, p.clone(), None, None);
        let s = d.uninstall().unwrap();
        assert!(!p.plist().exists() && !s.installed);
        assert_eq!(
            host.calls_to("launchctl bootout"),
            [format!("launchctl bootout gui/501/{LAUNCHD_LABEL}")]
        );
        assert_eq!(host.calls_to("spawn"), ["spawn /opt/argus/bin/argus serve --port 8787"]);
        assert!(s.message.unwrap().contains("until logout"));
    }
}
