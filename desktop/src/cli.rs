//! Runs the `argus` command-line tool (DESIGN.md section 5) by absolute path, never through
//! `PATH` (other tools named `argus` exist). Every command gets `--json` and prints one JSON
//! object; it exits 0 on success and 1 with `{"ok": false, "error": "…"}` on failure.
//!
//! The CLI is found in this order: the path saved in Settings, `~/.local/bin/argus`, then
//! `~/.local/bin/lge` (installs from before the rename). Commands block, so [`spawn`] runs them
//! on the background executor.
//!
//! An app from the .dmg brings an `argus` of its own and installs that one ([`Engine`], DESIGN.md
//! section 12).

mod engine;

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use gpui::{App, AppContext as _, Task};
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::api::models::{coerce, wire};

pub use engine::Engine;

/// Why a CLI call failed.
#[derive(Debug, Clone, PartialEq)]
pub enum CliError {
    /// No executable found; `searched` lists the paths that were tried.
    Missing { searched: Vec<PathBuf> },
    /// The process could not be started.
    Spawn(String),
    /// The installed CLI is too old for this subcommand.
    Unsupported { command: String, message: String },
    /// The command ran and reported a failure.
    Failed { command: String, message: String },
    /// The command printed something that is not the expected JSON.
    BadOutput { command: String, message: String },
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Missing { searched } => {
                let list: Vec<String> = searched.iter().map(|p| p.display().to_string()).collect();
                write!(
                    f,
                    "The argus command-line tool was not found (looked in {}). Install Argus from its \
                     disk image or with scripts/install-macos.sh, or set the tool's path in Settings.",
                    if list.is_empty() {
                        "no folder: HOME is not set".to_string()
                    } else {
                        list.join(", ")
                    }
                )
            }
            Self::Spawn(why) => write!(f, "The argus tool could not be started: {why}"),
            Self::Unsupported { command, message } => {
                write!(
                    f,
                    "The installed argus tool is too old for `{command}` ({message}). Update Argus first."
                )
            }
            Self::Failed { command, message } => write!(f, "`{command}` failed: {message}"),
            Self::BadOutput { command, message } => write!(f, "`{command}` printed an unexpected answer: {message}"),
        }
    }
}

impl std::error::Error for CliError {}

wire! {
    /// `argus daemon status|start|stop|restart --json` and `argus install --json`.
    pub struct DaemonStatus {
        pub ok: bool,
        pub installed: bool,
        pub label: String,
        pub plist: Option<String>,
        pub launchd: bool,
        pub running: bool,
        pub pid: Option<i64>,
        pub url: String,
        pub version: Option<String>,
        pub binary: String,
        pub log: String,
        /// Set by start/stop/restart.
        pub message: Option<String>,
        pub error: Option<String>,
    }

    /// `argus daemon logs --json [--lines N]`.
    pub struct DaemonLogs {
        pub ok: bool,
        pub log: String,
        pub lines: Vec<String>,
        pub error: Option<String>,
    }

    /// Whether what Codex's commands print is shortened before Codex reads it.
    pub struct WrapStatus {
        /// Argus's hook is in Codex's hooks.json.
        pub on: bool,
        /// The person has trusted it in Codex, so Codex runs it.
        pub trusted: bool,
        /// Why commands stay as they are although the hook is there, or would be, in plain words.
        pub blocked: Option<String>,
        /// What the person still has to do in Codex, in plain words.
        pub todo: Option<String>,
        /// Other hooks of the person's that see or change commands, and what that means for them.
        pub beside: Option<String>,
        pub file: String,
    }

    /// `argus codex status|connect|disconnect|wrap --json`.
    pub struct CodexStatus {
        pub ok: bool,
        pub config: String,
        /// Argus's line is in Codex's config.toml.
        pub connected: bool,
        /// Codex's requests do go through Argus; `None` from a CLI before 0.3.2, which does not say.
        pub effective: Option<bool>,
        pub base_url: Option<String>,
        pub other_url: Option<String>,
        /// `other_url` is Argus's own line, written for another port: connecting points it at this one.
        pub other_argus: bool,
        /// Connecting keeps the line of `other_url` in a comment, and disconnecting puts it back.
        /// False from a CLI before 0.3.2, which does not.
        pub other_kept: bool,
        pub mcp: bool,
        pub backup: Option<String>,
        /// The exact lines Argus writes into Codex's config.toml.
        pub lines: Vec<String>,
        /// The address `connect --force` replaced, which `disconnect` puts back.
        pub replaced: Option<String>,
        /// Why Codex's requests do not go through Argus whatever config.toml says (another
        /// provider, or a company setting), in plain words.
        pub blocked: Option<String>,
        /// The company's list of approved MCP servers leaves out the graph tools, or approves
        /// them only as another server, in plain words.
        pub mcp_blocked: Option<String>,
        /// `None` from a CLI before 0.4.0, which cannot shorten what commands print.
        pub wrap: Option<WrapStatus>,
        /// What the person has to look after since the change that this answers: why Argus's hook
        /// stays, or hooks of theirs that Codex wants to have trusted again.
        pub warning: Option<String>,
        /// What to know now that it is connected: about sessions that are open, and who answers
        /// Codex's approval questions. Only the answer to `connect` has it.
        pub next: Option<String>,
        pub error: Option<String>,
    }

    /// `argus update check --json`.
    pub struct UpdateCheck {
        pub ok: bool,
        pub current: String,
        pub latest: Option<String>,
        pub available: bool,
        pub url: String,
        /// `"download" | "source" | "none"`.
        pub method: String,
        pub source_dir: Option<String>,
        pub error: Option<String>,
    }

    /// `argus update apply --json`.
    pub struct UpdateApply {
        pub ok: bool,
        pub from: String,
        pub to: String,
        pub restarted: bool,
        pub message: String,
        pub error: Option<String>,
    }

    /// `argus migrate --json [--dry-run]`.
    pub struct Migrate {
        pub ok: bool,
        pub from: String,
        pub to: String,
        pub moved: bool,
        pub reason: String,
        pub error: Option<String>,
    }
}

impl CodexStatus {
    /// Codex's model requests go through Argus. A CLI that does not say: when its line is there.
    pub fn through_argus(&self) -> bool {
        self.effective.unwrap_or(self.connected) && self.blocked().is_none()
    }

    /// Why connecting has no effect: Codex uses another provider, or the company sets its address.
    pub fn blocked(&self) -> Option<&str> {
        self.blocked.as_deref().filter(|why| !why.is_empty())
    }

    /// The address in config.toml that is not Argus's.
    pub fn other_url(&self) -> Option<&str> {
        self.other_url.as_deref().filter(|url| !url.is_empty())
    }

    /// Why Codex does not use the graph tools, when the company's list leaves them out.
    pub fn mcp_blocked(&self) -> Option<&str> {
        self.mcp_blocked.as_deref().filter(|why| !why.is_empty())
    }
}

/// `argus daemon <action>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DaemonAction {
    Status,
    Start,
    Stop,
    Restart,
}

impl DaemonAction {
    /// The subcommand word.
    pub fn word(self) -> &'static str {
        match self {
            Self::Status => "status",
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
        }
    }

    /// What the UI shows while it runs.
    pub fn progress(self) -> &'static str {
        match self {
            Self::Status => "Checking…",
            Self::Start => "Starting…",
            Self::Stop => "Stopping…",
            Self::Restart => "Restarting…",
        }
    }
}

/// `$HOME`, if set and absolute.
pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from).filter(|p| p.is_absolute())
}

/// The paths tried, in order: the Settings value, then `<home>/.local/bin/argus` and `…/lge`.
pub fn candidates(settings_path: Option<&Path>, home: Option<&Path>) -> Vec<PathBuf> {
    let mut out = Vec::new();
    if let Some(path) = settings_path.filter(|p| p.is_absolute()) {
        out.push(path.to_path_buf());
    }
    if let Some(home) = home {
        out.push(home.join(".local/bin/argus"));
        out.push(home.join(".local/bin/lge"));
    }
    out
}

/// Finds the CLI under `home` (testable form of [`locate`]).
pub fn locate_in(settings_path: Option<&Path>, home: Option<&Path>) -> Result<PathBuf, CliError> {
    let searched = candidates(settings_path, home);
    searched
        .iter()
        .find(|path| is_executable_file(path))
        .cloned()
        .ok_or(CliError::Missing { searched })
}

/// Finds the CLI under `$HOME`.
pub fn locate(settings_path: Option<&Path>) -> Result<PathBuf, CliError> {
    locate_in(settings_path, home_dir().as_deref())
}

fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt as _;
    std::fs::metadata(path).is_ok_and(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
}

/// `cli`, run from the home folder and with the system's folders on PATH: an app started from
/// Finder gets a minimal environment, and the CLI calls launchctl, codesign and git by name.
fn command(cli: &Path) -> Command {
    let mut command = Command::new(cli);
    command.stdin(Stdio::null());
    let path = std::env::var("PATH").unwrap_or_default();
    let mut dirs: Vec<&str> = path.split(':').filter(|d| !d.is_empty()).collect();
    for system in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
        if !dirs.contains(&system) {
            dirs.push(system);
        }
    }
    command.env("PATH", dirs.join(":"));
    if let Some(home) = home_dir() {
        command.current_dir(home);
    }
    command
}

/// Runs `<cli> <args…> --json` and returns its JSON object. Blocks until the command exits.
pub fn run_blocking(cli: &Path, args: &[String]) -> Result<Value, CliError> {
    let command_text = format!(
        "{} {} --json",
        cli.file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default(),
        args.join(" ")
    );
    let mut command = command(cli);
    command.args(args).arg("--json");
    let output = command.output().map_err(|e| CliError::Spawn(e.to_string()))?;
    parse_output(&command_text, output.status.success(), &output.stdout, &output.stderr)
}

/// Interprets a finished command (separate from [`run_blocking`] so it can be tested).
pub fn parse_output(command: &str, success: bool, stdout: &[u8], stderr: &[u8]) -> Result<Value, CliError> {
    let stdout = String::from_utf8_lossy(stdout);
    let stderr = String::from_utf8_lossy(stderr);
    let json = stdout
        .trim()
        .lines()
        .rev()
        .find_map(|line| serde_json::from_str::<Value>(line.trim()).ok().filter(Value::is_object))
        .or_else(|| {
            serde_json::from_str::<Value>(stdout.trim())
                .ok()
                .filter(Value::is_object)
        });
    let first_line = |text: &str| {
        text.lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .unwrap_or_default()
            .to_string()
    };
    match json {
        Some(value) if value.get("ok").and_then(Value::as_bool) == Some(false) || !success => {
            let message = value
                .get("error")
                .and_then(Value::as_str)
                .map(str::to_string)
                .filter(|m| !m.is_empty())
                .unwrap_or_else(|| first_line(&stderr));
            Err(CliError::Failed {
                command: command.to_string(),
                message,
            })
        }
        Some(value) => Ok(value),
        None => {
            let message = first_line(&stderr);
            let message = if message.is_empty() {
                first_line(&stdout)
            } else {
                message
            };
            let lowered = stderr.to_ascii_lowercase();
            if !success
                && (lowered.contains("unrecognized subcommand")
                    || lowered.contains("unexpected argument")
                    || lowered.contains("unrecognized argument"))
            {
                Err(CliError::Unsupported {
                    command: command.to_string(),
                    message,
                })
            } else if !success {
                Err(CliError::Failed {
                    command: command.to_string(),
                    message,
                })
            } else {
                Err(CliError::BadOutput {
                    command: command.to_string(),
                    message: "no JSON object on stdout".into(),
                })
            }
        }
    }
}

/// Finds the CLI and runs `args` on the background executor, parsing the answer into `T`.
pub fn spawn<T>(cx: &App, settings_path: Option<PathBuf>, args: Vec<String>) -> Task<Result<T, CliError>>
where
    T: DeserializeOwned + Default + Send + 'static,
{
    cx.background_spawn(async move {
        let cli = locate(settings_path.as_deref())?;
        let value = run_blocking(&cli, &args)?;
        Ok(coerce(&value))
    })
}

/// `argus daemon <action> --json`.
pub fn daemon(cx: &App, settings_path: Option<PathBuf>, action: DaemonAction) -> Task<Result<DaemonStatus, CliError>> {
    spawn(cx, settings_path, vec!["daemon".into(), action.word().into()])
}

/// `argus update check --json`.
pub fn update_check(cx: &App, settings_path: Option<PathBuf>) -> Task<Result<UpdateCheck, CliError>> {
    spawn(cx, settings_path, vec!["update".into(), "check".into()])
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    pub(super) fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("argus-desktop-cli-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    pub(super) fn make_executable(path: &Path) {
        make_script(path, "");
    }

    pub(super) fn make_script(path: &Path, body: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn locate_prefers_settings_then_argus_then_lge() {
        let home = temp_dir("locate");
        let error = locate_in(None, Some(&home)).unwrap_err();
        assert!(matches!(&error, CliError::Missing { searched } if searched.len() == 2));
        assert!(error.to_string().contains(".local/bin/argus"));

        make_executable(&home.join(".local/bin/lge"));
        assert_eq!(locate_in(None, Some(&home)).unwrap(), home.join(".local/bin/lge"));
        make_executable(&home.join(".local/bin/argus"));
        assert_eq!(locate_in(None, Some(&home)).unwrap(), home.join(".local/bin/argus"));
        let custom = home.join("custom/argus");
        make_executable(&custom);
        assert_eq!(locate_in(Some(&custom), Some(&home)).unwrap(), custom);

        // A non-executable file is skipped.
        let plain = home.join("plain");
        std::fs::write(&plain, "").unwrap();
        assert_eq!(
            locate_in(Some(&plain), Some(&home)).unwrap(),
            home.join(".local/bin/argus")
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn parses_success_failure_and_old_cli_output() {
        let ok = parse_output(
            "argus daemon status --json",
            true,
            br#"{"ok":true,"running":true,"pid":42}"#,
            b"",
        )
        .unwrap();
        let status: DaemonStatus = coerce(&ok);
        assert!(status.running);
        assert_eq!(status.pid, Some(42));

        let failed = parse_output("x", false, br#"{"ok":false,"error":"launchctl said no"}"#, b"").unwrap_err();
        assert_eq!(
            failed,
            CliError::Failed {
                command: "x".into(),
                message: "launchctl said no".into()
            }
        );

        let old = parse_output(
            "x",
            false,
            b"",
            b"error: unrecognized subcommand 'daemon'\n\nUsage: lge",
        )
        .unwrap_err();
        assert!(matches!(old, CliError::Unsupported { .. }), "{old:?}");

        let noisy = parse_output("x", true, b"starting\n{\"ok\":true}\n", b"").unwrap();
        assert_eq!(noisy["ok"], true);
    }

    #[test]
    fn codex_status_says_whether_requests_go_through_argus() {
        let parse = |json: serde_json::Value| -> CodexStatus { coerce(&json) };
        // A CLI from before 0.3.2 does not say: its line counts.
        let old = parse(serde_json::json!({"ok": true, "connected": true, "lines": ["a"]}));
        assert!(old.through_argus() && old.blocked().is_none());
        assert!(!parse(serde_json::json!({"ok": true, "connected": false})).through_argus());

        let why = "Codex uses the provider 'acme-gateway' set by your company (/etc/codex/requirements.toml), so its \
                   requests do not go through Argus.";
        let blocked = parse(serde_json::json!({
            "ok": true, "connected": true, "effective": false, "blocked": why,
            "provider": {"value": "acme-gateway", "source": "/etc/codex/requirements.toml", "company": true},
            "mcp_blocked": "", "other_url": ""
        }));
        assert!(!blocked.through_argus());
        assert_eq!(blocked.blocked(), Some(why));
        assert_eq!((blocked.mcp_blocked(), blocked.other_url()), (None, None));

        let own = parse(serde_json::json!({"ok": true, "connected": false, "effective": true}));
        assert!(own.through_argus(), "another provider whose address is Argus");

        // What connecting does with another address; a CLI before 0.3.2 does not say, and keeps nothing.
        let kept = parse(serde_json::json!({"ok": true, "other_url": "https://gw.example/v1", "other_kept": true}));
        assert!(kept.other_kept && !kept.other_argus);
        let port = parse(serde_json::json!({"ok": true, "other_url": "http://127.0.0.1:8787/v1", "other_argus": true}));
        assert!(port.other_argus && !port.other_kept);
        assert!(!old.other_kept && !old.other_argus);
    }
}
