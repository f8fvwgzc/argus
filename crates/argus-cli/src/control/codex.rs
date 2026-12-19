//! `argus codex status|connect|disconnect`: Codex's model requests through Argus, or back to
//! OpenAI directly, in Codex's `config.toml` (`$CODEX_HOME`, default `~/.codex`).
//!
//! Connecting writes two lines at the very top of the file, as the install script always has:
//! the marker comment and `openai_base_url = "http://127.0.0.1:<port>/v1"`, then a blank line.
//! A top-level key must come before the first `[section]`, so the top is the one place that
//! is always right. Disconnecting removes exactly those lines (under the old lge marker too),
//! so a file Argus added only its lines to comes back byte for byte.
//!
//! The file is read with `toml_edit`, which keeps the positions of what it parsed: the edits
//! touch only the bytes of those lines, and the result is parsed again before it is written.
//! Writes are atomic (a new file, then a rename) and keep the file's mode (600 for a new
//! one). Before the first change of the address, the file is copied once to
//! `config.toml.before-argus`; a `config.toml.before-lge` of an install from before the rename
//! holds the config from before any proxy, so it is kept and no second copy is made. Only when
//! an address of the user's is replaced (`--force`) and no backup holds the file as it is then,
//! another one is made beside it (`config.toml.before-argus-2`, …).
//!
//! The graph tools are registered with Codex's own command (`codex mcp add local_graph --url
//! http://127.0.0.1:<port>/mcp`), and removed on disconnect when they point at this daemon.
//! The key `local_graph` never changes: Codex names the tools after it.

use super::daemon::{Daemon, Places, DEFAULT_PORT};
use super::host::{write_atomic, Host, System};
use super::{finish, Failure, Outcome};
use argus_bench::ab::codex_points_at;
use serde::Serialize;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// The comment above the line, as Argus writes it.
pub const MARK: &str = "# Model requests go through the local Argus proxy. Remove this line to stop.";
/// The comment installs from before the rename wrote.
pub const LEGACY_MARK: &str = "# Model requests go through the local lge proxy. Remove this line to stop.";
/// Codex's MCP key for the graph tools; the tool names are built from it, so it never changes.
pub const MCP_KEY: &str = "local_graph";
const KEY: &str = "openai_base_url";

#[derive(clap::Args)]
pub struct CodexArgs {
    #[command(subcommand)]
    pub cmd: CodexCmd,
    /// Print one JSON object on stdout (for the desktop app and scripts).
    #[arg(long, global = true)]
    pub json: bool,
    /// The daemon's port. Default: the port of ARGUS_DAEMON, else the installed LaunchAgent's, else 8787.
    #[arg(long, global = true)]
    pub port: Option<u16>,
}

#[derive(clap::Subcommand)]
pub enum CodexCmd {
    /// Whether Codex sends its model requests through Argus, and the graph tools' registration.
    Status,
    /// Send Codex's model requests through Argus and register the graph tools (MCP local_graph).
    Connect {
        /// Replace an openai_base_url that points somewhere else (the file is backed up first).
        #[arg(long)]
        force: bool,
    },
    /// Send Codex's model requests to OpenAI directly again: remove the lines Argus wrote.
    Disconnect,
}

/// Codex's config and its backups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexPaths {
    pub config: PathBuf,
    /// `config.toml.before-argus`, made once before the first change.
    pub backup: PathBuf,
    /// `config.toml.before-lge`, made by installs from before the rename; kept and used.
    pub legacy_backup: PathBuf,
}

impl CodexPaths {
    pub fn new(codex_home: &Path) -> CodexPaths {
        let config = codex_home.join("config.toml");
        let beside = |suffix: &str| codex_home.join(format!("config.toml.{suffix}"));
        CodexPaths {
            backup: beside("before-argus"),
            legacy_backup: beside("before-lge"),
            config,
        }
    }

    /// The backup to point people at: the one from before lge when it exists.
    pub fn backup_in_use(&self) -> Option<&Path> {
        [&self.legacy_backup, &self.backup]
            .into_iter()
            .find(|p| p.is_file())
            .map(PathBuf::as_path)
    }
}

/// `argus codex status` (and connect/disconnect, with `message`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CodexStatus {
    pub ok: bool,
    pub config: String,
    /// The top-level `openai_base_url` is this daemon (`localhost` or `127.0.0.1`, any final `/`).
    pub connected: bool,
    pub base_url: Option<String>,
    /// `base_url` when it points somewhere else.
    pub other_url: Option<String>,
    /// The config has `[mcp_servers.local_graph]`.
    pub mcp: bool,
    pub backup: Option<String>,
    /// The exact lines `connect` writes.
    pub lines: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// The daemon's address as Codex is given it.
fn base(port: u16) -> String {
    format!("http://127.0.0.1:{port}")
}

/// The two lines `connect` writes at the top of the file.
pub fn lines(port: u16) -> [String; 2] {
    [MARK.to_string(), format!("{KEY} = \"{}/v1\"", base(port))]
}

/// An address as compared: no surrounding space or final `/`, `localhost` as `127.0.0.1`, lower case.
fn norm(url: &str) -> String {
    url.trim()
        .trim_end_matches('/')
        .replace("://localhost", "://127.0.0.1")
        .to_ascii_lowercase()
}

/// How the graph tools are registered.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Mcp {
    /// By address (`url = ...`).
    Url(String),
    /// By command (`command = ...`, as `argus init --register` does), or otherwise.
    Other,
}

/// What the config holds, with where the line of `openai_base_url` is.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Seen {
    /// The top-level `openai_base_url`: the string, or the value's text when it is not one.
    base_url: Option<String>,
    /// The bytes of the line(s) that hold it, with the line end.
    line: Option<Range<usize>>,
    mcp: Option<Mcp>,
}

fn read(text: &str) -> Result<Seen, String> {
    let doc = toml_edit::Document::parse(text).map_err(|e| {
        let line = e
            .span()
            .map(|s| text[..s.start.min(text.len())].matches('\n').count() + 1);
        match line {
            Some(line) => format!("it is not valid TOML (line {line}: {})", e.message().trim()),
            None => format!("it is not valid TOML ({})", e.message().trim()),
        }
    })?;
    let mut seen = Seen::default();
    if let Some((key, item)) = doc.as_table().get_key_value(KEY) {
        seen.base_url = Some(match item.as_str() {
            Some(url) => url.to_string(),
            None => item.to_string().trim().to_string(),
        });
        if let (Some(k), Some(v)) = (key.span(), item.span()) {
            seen.line = Some(line_bounds(text, k.start, v.end));
        }
    }
    seen.mcp = doc
        .as_table()
        .get("mcp_servers")
        .and_then(|servers| servers.as_table_like())
        .and_then(|servers| servers.get(MCP_KEY))
        .map(|entry| {
            match entry
                .as_table_like()
                .and_then(|t| t.get("url"))
                .and_then(|u| u.as_str())
            {
                Some(url) => Mcp::Url(url.to_string()),
                None => Mcp::Other,
            }
        });
    Ok(seen)
}

/// From the start of the line that holds byte `start` to after the line end that follows byte `end`.
fn line_bounds(text: &str, start: usize, end: usize) -> Range<usize> {
    let bom = if text.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    let from = text[..start].rfind('\n').map_or(bom.min(start), |i| i + 1);
    let to = text[end..].find('\n').map_or(text.len(), |i| end + i + 1);
    from..to
}

/// The line before the one that starts at `start`: its start and its text with its line end.
/// A byte order mark at the start of the file is not part of the first line.
fn previous_line(text: &str, start: usize) -> Option<(usize, &str)> {
    let bom = if text.starts_with('\u{feff}') {
        '\u{feff}'.len_utf8()
    } else {
        0
    };
    if start <= bom {
        return None;
    }
    let from = text[..start - 1].rfind('\n').map_or(bom, |i| i + 1);
    Some((from, &text[from..start]))
}

/// The line that starts at `at`, with its line end.
fn next_line(text: &str, at: usize) -> Option<&str> {
    let rest = text.get(at..).filter(|r| !r.is_empty())?;
    Some(rest.find('\n').map_or(rest, |i| &rest[..=i]))
}

fn without_line_end(line: &str) -> &str {
    line.trim_end_matches(['\n', '\r'])
}

fn is_mark(line: &str) -> bool {
    let line = without_line_end(line);
    line == MARK || line == LEGACY_MARK
}

/// Whether the line of `openai_base_url` is Argus's: it points at this daemon, or it is a
/// loopback address under Argus's marker (written for another port).
fn is_argus_line(text: &str, seen: &Seen, port: u16) -> bool {
    if codex_points_at(text, &base(port)) {
        return true;
    }
    let (Some(url), Some(line)) = (&seen.base_url, &seen.line) else {
        return false;
    };
    let url = norm(url);
    url.starts_with("http://127.0.0.1:")
        && url.ends_with("/v1")
        && previous_line(text, line.start).is_some_and(|(_, prev)| is_mark(prev))
}

/// `text` without the line `line`; with the marker above it when there is one, and then also
/// the blank line after it that `connect` writes.
fn without_line(text: &str, line: &Range<usize>) -> String {
    let (mut from, mut to) = (line.start, line.end);
    if let Some((start, prev)) = previous_line(text, from) {
        if is_mark(prev) {
            from = start;
            if let Some(blank) = next_line(text, to).filter(|l| l.trim().is_empty()) {
                to += blank.len();
            }
        }
    }
    format!("{}{}", &text[..from], &text[to..])
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Connected {
    /// It pointed at Argus already; `renamed` when the old lge marker was changed to Argus's.
    Already { renamed: bool },
    /// The lines were added; `replaced` is the address that was there (with --force).
    Added { replaced: Option<String> },
}

/// The config connected to the daemon on `port`, or why it is refused.
fn connect_text(text: &str, port: u16, force: bool) -> Result<(String, Connected), String> {
    let seen = read(text)?;
    if codex_points_at(text, &base(port)) {
        let renamed = seen
            .line
            .as_ref()
            .and_then(|line| previous_line(text, line.start))
            .filter(|(_, prev)| without_line_end(prev) == LEGACY_MARK)
            .map(|(from, prev)| {
                let ending = &prev[LEGACY_MARK.len()..];
                format!("{}{MARK}{ending}{}", &text[..from], &text[from + prev.len()..])
            });
        return Ok(match renamed {
            Some(new) => (new, Connected::Already { renamed: true }),
            None => (text.to_string(), Connected::Already { renamed: false }),
        });
    }
    let mut rest = text.to_string();
    let mut replaced = None;
    if let Some(url) = &seen.base_url {
        if !force {
            return Err(format!(
                "it already sends Codex's model requests to {url}; remove that line, or connect with --force (the \
                 file is backed up first)"
            ));
        }
        let line = seen.line.as_ref().ok_or("cannot find the line of openai_base_url")?;
        rest = without_line(text, line);
        replaced = Some(url.clone());
    }
    let (bom, body) = match rest.strip_prefix('\u{feff}') {
        Some(body) => ("\u{feff}", body),
        None => ("", rest.as_str()),
    };
    let [mark, line] = lines(port);
    let new = format!("{bom}{mark}\n{line}\n\n{body}");
    if !codex_points_at(&new, &base(port)) {
        return Err("after the edit it would not point at Argus; nothing was written".to_string());
    }
    Ok((new, Connected::Added { replaced }))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Disconnected {
    Removed,
    /// It points somewhere else; left as it is.
    NotOurs(String),
    Nothing,
}

/// The config without Argus's lines.
fn disconnect_text(text: &str, port: u16) -> Result<(String, Disconnected), String> {
    let seen = read(text)?;
    match (&seen.base_url, &seen.line) {
        (Some(_), Some(line)) if is_argus_line(text, &seen, port) => {
            Ok((without_line(text, line), Disconnected::Removed))
        }
        (Some(url), _) => Ok((text.to_string(), Disconnected::NotOurs(url.clone()))),
        _ => Ok((text.to_string(), Disconnected::Nothing)),
    }
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

/// Codex's config, for the daemon on one port.
pub struct Codex<'a> {
    pub host: &'a dyn Host,
    pub paths: CodexPaths,
    pub port: u16,
}

impl Codex<'_> {
    fn fail(&self, why: impl std::fmt::Display) -> Failure {
        Failure::new(format!("{}: {why}", self.paths.config.display()))
    }

    fn read_text(&self) -> Outcome<String> {
        match std::fs::read_to_string(&self.paths.config) {
            Ok(text) => Ok(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(self.fail(format!("cannot read it: {e}"))),
        }
    }

    fn report(&self, text: &str) -> Outcome<CodexStatus> {
        let seen = read(text).map_err(|e| self.fail(e))?;
        let connected = codex_points_at(text, &base(self.port));
        Ok(CodexStatus {
            ok: true,
            config: path_text(&self.paths.config),
            connected,
            base_url: seen.base_url.clone(),
            other_url: seen.base_url.filter(|_| !connected),
            mcp: seen.mcp.is_some(),
            backup: self.paths.backup_in_use().map(path_text),
            lines: lines(self.port).to_vec(),
            message: None,
        })
    }

    pub fn status(&self) -> Outcome<CodexStatus> {
        self.report(&self.read_text()?)
    }

    /// Copy the config, which holds `text`, to `config.toml.before-argus` unless a backup exists
    /// (or there is no config). When an address is `replaced`, a backup with other text is not
    /// enough: the copy then gets the next free name.
    fn back_up(&self, text: &str, replaced: bool) -> Outcome<Option<PathBuf>> {
        let holds_it = |backup: &Path| std::fs::read_to_string(backup).is_ok_and(|kept| kept == text);
        if let Some(kept) = self.paths.backup_in_use().filter(|kept| !replaced || holds_it(kept)) {
            return Ok(Some(kept.to_path_buf()));
        }
        if !self.paths.config.exists() {
            return Ok(None);
        }
        let mut backup = self.paths.backup.clone();
        for n in 2.. {
            if !backup.exists() {
                break;
            }
            if holds_it(&backup) {
                return Ok(Some(backup));
            }
            backup = self.paths.backup.with_extension(format!("before-argus-{n}"));
        }
        std::fs::copy(&self.paths.config, &backup)
            .map_err(|e| self.fail(format!("cannot back it up to {}: {e}", backup.display())))?;
        Ok(Some(backup))
    }

    fn write(&self, text: &str) -> Outcome<()> {
        write_atomic(&self.paths.config, text, 0o600).map_err(|e| self.fail(format!("cannot write it: {e}")))
    }

    fn mcp_url(&self) -> String {
        format!("{}/mcp", base(self.port))
    }

    /// Run `codex <args>`; a note for the message.
    fn codex(&self, args: &[&str]) -> Result<(), String> {
        let Some(codex) = self.host.find_program("codex") else {
            return Err(format!("codex was not found; run  codex {}", args.join(" ")));
        };
        let words: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        let out = self.host.run(&codex.to_string_lossy(), &words, None);
        if out.ok() {
            Ok(())
        } else {
            Err(format!("`codex {}` failed: {}", args.join(" "), out.why()))
        }
    }

    fn register_mcp(&self, text: &str) -> String {
        let url = self.mcp_url();
        match read(text).ok().and_then(|s| s.mcp) {
            Some(Mcp::Url(u)) if norm(&u) == norm(&url) => {
                return format!("the graph tools ({MCP_KEY}) were registered already")
            }
            Some(Mcp::Other) => return format!("the graph tools ({MCP_KEY}) stay registered as they are (by command)"),
            _ => {}
        }
        match self.codex(&["mcp", "add", MCP_KEY, "--url", &url]) {
            Ok(()) => format!("registered the graph tools with Codex ({MCP_KEY})"),
            Err(why) => format!("the graph tools are not registered: {why}"),
        }
    }

    fn unregister_mcp(&self, text: &str) -> Option<String> {
        let url = self.mcp_url();
        match read(text).ok().and_then(|s| s.mcp) {
            Some(Mcp::Url(u)) if norm(&u) == norm(&url) => Some(match self.codex(&["mcp", "remove", MCP_KEY]) {
                Ok(()) => format!("removed the graph tools ({MCP_KEY}) from Codex"),
                Err(why) => format!("the graph tools stay registered: {why}"),
            }),
            _ => None,
        }
    }

    pub fn connect(&self, force: bool) -> Outcome<CodexStatus> {
        let text = self.read_text()?;
        let (new, what) = connect_text(&text, self.port, force).map_err(|e| {
            let failure = self.fail(e);
            match self.report(&text) {
                Ok(state) => failure.with_state(&state),
                Err(_) => failure,
            }
        })?;
        let mut notes = Vec::new();
        match &what {
            Connected::Already { renamed } => notes.push(format!(
                "Codex already sends its model requests through Argus{}",
                if *renamed { " (its comment now says Argus)" } else { "" }
            )),
            Connected::Added { replaced } => {
                let backup = self.back_up(&text, replaced.is_some())?;
                notes.push(match replaced {
                    Some(url) => format!("Codex now sends its model requests through Argus in place of {url}"),
                    None => "Codex now sends its model requests through Argus".to_string(),
                });
                if let Some(backup) = backup {
                    notes.push(format!("its config from before is at {}", backup.display()));
                }
            }
        }
        if new != text {
            if let Some(dir) = self.paths.config.parent() {
                std::fs::create_dir_all(dir).map_err(|e| self.fail(format!("cannot create {}: {e}", dir.display())))?;
            }
            self.write(&new)?;
        }
        notes.push(self.register_mcp(&new));
        let mut status = self.status()?;
        status.message = Some(notes.join("; "));
        Ok(status)
    }

    pub fn disconnect(&self) -> Outcome<CodexStatus> {
        let text = self.read_text()?;
        let (new, what) = disconnect_text(&text, self.port).map_err(|e| self.fail(e))?;
        if new != text {
            self.write(&new)?;
        }
        let mut notes = vec![match what {
            Disconnected::Removed => "Codex sends its model requests to OpenAI directly again".to_string(),
            Disconnected::NotOurs(url) => {
                format!("Codex sends its model requests to {url}, not through Argus: left as it is")
            }
            Disconnected::Nothing => "Codex was not connected to Argus".to_string(),
        }];
        notes.extend(self.unregister_mcp(&new));
        let mut status = self.status()?;
        status.message = Some(notes.join("; "));
        Ok(status)
    }
}

/// For a person.
pub fn render(s: &CodexStatus) -> String {
    let mut out = String::new();
    if let Some(message) = &s.message {
        out.push_str(message);
        out.push('\n');
    }
    match (&s.base_url, s.connected) {
        (Some(url), true) => out.push_str(&format!("Codex sends its model requests through Argus ({url})\n")),
        (Some(url), false) => out.push_str(&format!("Codex sends its model requests to {url}\n")),
        (None, _) => out.push_str("Codex sends its model requests to OpenAI directly (argus codex connect)\n"),
    }
    out.push_str(&format!(
        "Graph tools (MCP {MCP_KEY}): {}\nConfig: {}\n",
        if s.mcp { "registered" } else { "not registered" },
        s.config
    ));
    if let Some(backup) = &s.backup {
        out.push_str(&format!("Backup from before Argus: {backup}\n"));
    }
    out
}

/// `argus codex ...`.
pub fn run(args: &CodexArgs) -> anyhow::Result<()> {
    let env = std::env::var("ARGUS_DAEMON").ok();
    let port = match Places::detect() {
        Ok(places) => Daemon::new(&System, places, args.port, env.as_deref()).target.port,
        Err(_) => args.port.unwrap_or(DEFAULT_PORT),
    };
    let codex = Codex {
        host: &System,
        paths: CodexPaths::new(&argus_usage::codex_home()),
        port,
    };
    let outcome = match &args.cmd {
        CodexCmd::Status => codex.status(),
        CodexCmd::Connect { force } => codex.connect(*force),
        CodexCmd::Disconnect => codex.disconnect(),
    };
    finish(args.json, outcome, render)
}

#[cfg(test)]
mod tests {
    use super::super::host::fake::FakeHost;
    use super::super::host::Output;
    use super::*;

    const LINE: &str = "openai_base_url = \"http://127.0.0.1:8787/v1\"";

    fn host() -> FakeHost {
        let mut host = FakeHost::new();
        host.programs.insert("codex".into(), PathBuf::from("/fake/bin/codex"));
        host
    }

    fn codex<'a>(host: &'a FakeHost, home: &Path) -> Codex<'a> {
        Codex {
            host,
            paths: CodexPaths::new(home),
            port: 8787,
        }
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[cfg(unix)]
    fn write_private(path: &Path, text: &str) {
        use std::os::unix::fs::PermissionsExt;
        std::fs::write(path, text).unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    }

    const ORIGINAL: &str = "# my settings\nmodel = \"gpt-5.5\"\nmodel_reasoning_effort = \"high\"\n\n\
                            [projects.\"/work/a\"]\ntrust_level = \"trusted\"\n";

    #[cfg(unix)]
    #[test]
    fn connect_then_disconnect_gives_back_the_file_byte_for_byte() {
        for original in [
            ORIGINAL,
            "",
            "model = \"x\"",
            "\n\nmodel = 1\r\n[a]\r\nb = 2\r\n",
            "[mcp_servers.other]\ncommand = \"x\"\n",
            "\u{feff}model = 1\n",
        ] {
            let home = tempfile::tempdir().unwrap();
            let host = host();
            let c = codex(&host, home.path());
            write_private(&c.paths.config, original);
            let s = c.connect(false).unwrap();
            assert!(s.connected && s.other_url.is_none(), "{original:?}");
            let text = std::fs::read_to_string(&c.paths.config).unwrap();
            let body = text.trim_start_matches('\u{feff}');
            assert!(body.starts_with(&format!("{MARK}\n{LINE}\n\n")), "{text:?}");
            assert_eq!(mode(&c.paths.config), 0o600);
            assert_eq!(std::fs::read_to_string(&c.paths.backup).unwrap(), original);
            assert_eq!(s.backup.as_deref(), Some(c.paths.backup.to_str().unwrap()));
            assert_eq!(
                host.calls(),
                ["codex mcp add local_graph --url http://127.0.0.1:8787/mcp"]
            );

            let s = c.disconnect().unwrap();
            assert!(!s.connected && s.base_url.is_none());
            assert_eq!(
                std::fs::read_to_string(&c.paths.config).unwrap(),
                original,
                "{original:?}"
            );
            assert_eq!(mode(&c.paths.config), 0o600);
            // The registration was by another command; Codex's own file holds none here.
            assert_eq!(host.calls().len(), 1);
        }
    }

    #[test]
    fn a_missing_config_is_created_private_without_a_backup() {
        let home = tempfile::tempdir().unwrap();
        let host = host();
        let c = codex(&host, &home.path().join("codex"));
        let s = c.status().unwrap();
        assert!(!s.connected && !s.mcp && s.backup.is_none());
        assert_eq!(s.lines, [MARK.to_string(), LINE.to_string()]);
        let s = c.connect(false).unwrap();
        assert!(s.connected && s.backup.is_none());
        assert_eq!(
            std::fs::read_to_string(&c.paths.config).unwrap(),
            format!("{MARK}\n{LINE}\n\n")
        );
        #[cfg(unix)]
        assert_eq!(mode(&c.paths.config), 0o600);
        let keys: Vec<String> = serde_json::to_value(c.status().unwrap())
            .unwrap()
            .as_object()
            .unwrap()
            .keys()
            .cloned()
            .collect();
        assert_eq!(
            keys,
            [
                "ok",
                "config",
                "connected",
                "base_url",
                "other_url",
                "mcp",
                "backup",
                "lines"
            ]
        );
    }

    #[test]
    fn already_connected_changes_nothing_but_the_old_marker() {
        let home = tempfile::tempdir().unwrap();
        let host = host();
        let c = codex(&host, home.path());
        let mcp = "[mcp_servers.local_graph]\nurl = \"http://localhost:8787/mcp/\"\n";
        // Argus's own marker, and spellings of the same address.
        for line in [LINE, "openai_base_url='http://localhost:8787/v1/'"] {
            let text = format!("{MARK}\n{line}\n\n{ORIGINAL}{mcp}");
            std::fs::write(&c.paths.config, &text).unwrap();
            let s = c.connect(false).unwrap();
            assert!(s.connected && s.mcp);
            assert!(s.message.unwrap().contains("already"));
            assert_eq!(std::fs::read_to_string(&c.paths.config).unwrap(), text);
        }
        // The marker of an install from before the rename: renamed in place, nothing else moves.
        let old = format!("{LEGACY_MARK}\r\n{LINE}\r\n\r\n{ORIGINAL}{mcp}");
        std::fs::write(&c.paths.config, &old).unwrap();
        let s = c.connect(false).unwrap();
        assert!(s.message.unwrap().contains("now says Argus"));
        assert_eq!(
            std::fs::read_to_string(&c.paths.config).unwrap(),
            old.replace(LEGACY_MARK, MARK)
        );
        assert!(!c.paths.backup.exists(), "nothing about the address changed: no backup");
        // Registered already: Codex is not asked again.
        assert!(host.calls().is_empty(), "{:?}", host.calls());

        // An old install's lines come out on disconnect too, with the URL-form registration.
        std::fs::write(&c.paths.config, format!("{LEGACY_MARK}\n{LINE}\n\n{ORIGINAL}{mcp}")).unwrap();
        c.disconnect().unwrap();
        assert_eq!(
            std::fs::read_to_string(&c.paths.config).unwrap(),
            format!("{ORIGINAL}{mcp}")
        );
        assert_eq!(host.calls(), ["codex mcp remove local_graph"]);
    }

    #[test]
    fn another_address_is_kept_unless_forced() {
        let home = tempfile::tempdir().unwrap();
        let host = host();
        let c = codex(&host, home.path());
        let text =
            format!("model = \"x\"\n# my gateway\nopenai_base_url = \"https://gw.example/v1\" # note\n{ORIGINAL}")
                .replacen("# my settings\nmodel = \"gpt-5.5\"\n", "", 1);
        std::fs::write(&c.paths.config, &text).unwrap();
        let s = c.status().unwrap();
        assert_eq!(s.other_url.as_deref(), Some("https://gw.example/v1"));
        assert!(!s.connected);

        let f = c.connect(false).unwrap_err();
        assert!(
            f.error.contains("https://gw.example/v1") && f.error.contains("--force"),
            "{}",
            f.error
        );
        assert_eq!(f.to_json()["other_url"], "https://gw.example/v1");
        assert_eq!(std::fs::read_to_string(&c.paths.config).unwrap(), text);
        assert!(!c.paths.backup.exists());
        assert!(host.calls().is_empty());

        let s = c.connect(true).unwrap();
        assert!(s.connected);
        assert!(s.message.unwrap().contains("in place of https://gw.example/v1"));
        assert_eq!(std::fs::read_to_string(&c.paths.backup).unwrap(), text);
        let now = std::fs::read_to_string(&c.paths.config).unwrap();
        assert_eq!(
            now,
            format!(
                "{MARK}\n{LINE}\n\n{}",
                text.replace("openai_base_url = \"https://gw.example/v1\" # note\n", "")
            )
        );

        // Disconnect does not touch an address that is not Argus's.
        std::fs::write(&c.paths.config, &text).unwrap();
        let s = c.disconnect().unwrap();
        assert!(s.message.unwrap().contains("left as it is"));
        assert_eq!(std::fs::read_to_string(&c.paths.config).unwrap(), text);
    }

    #[test]
    fn an_old_backup_from_before_lge_is_kept_and_used() {
        let home = tempfile::tempdir().unwrap();
        let host = host();
        let c = codex(&host, home.path());
        std::fs::write(&c.paths.config, ORIGINAL).unwrap();
        std::fs::write(&c.paths.legacy_backup, "from before any proxy\n").unwrap();
        let s = c.connect(false).unwrap();
        assert!(!c.paths.backup.exists());
        assert_eq!(s.backup.as_deref(), Some(c.paths.legacy_backup.to_str().unwrap()));
        assert_eq!(
            std::fs::read_to_string(&c.paths.legacy_backup).unwrap(),
            "from before any proxy\n"
        );
    }

    #[test]
    fn a_replaced_address_is_always_in_a_backup() {
        let home = tempfile::tempdir().unwrap();
        let host = host();
        let c = codex(&host, home.path());
        let read = |name: &str| std::fs::read_to_string(home.path().join(name)).unwrap();
        // An older backup, from before the address was set: never written over.
        std::fs::write(&c.paths.backup, "first\n").unwrap();
        for (text, backup) in [
            ("openai_base_url = \"http://one/v1\"\n", "config.toml.before-argus-2"),
            ("openai_base_url = \"http://two/v1\"\n", "config.toml.before-argus-3"),
            // Kept already: no further copy.
            ("openai_base_url = \"http://one/v1\"\n", "config.toml.before-argus-2"),
        ] {
            std::fs::write(&c.paths.config, text).unwrap();
            let message = c.connect(true).unwrap().message.unwrap();
            let path = home.path().join(backup);
            assert!(
                message.contains(&format!("before is at {};", path.display())),
                "{message}"
            );
            assert_eq!(read(backup), text);
            c.disconnect().unwrap();
        }
        assert_eq!(read("config.toml.before-argus"), "first\n");
        assert!(!home.path().join("config.toml.before-argus-4").exists());
        // Nothing is replaced: the first one is enough, as `disconnect` gives the file back.
        std::fs::write(&c.paths.config, ORIGINAL).unwrap();
        let message = c.connect(false).unwrap().message.unwrap();
        assert!(message.contains("before-argus;"), "{message}");
        assert!(!home.path().join("config.toml.before-argus-4").exists());
    }

    #[test]
    fn the_graph_tools_registration_follows_its_form() {
        let home = tempfile::tempdir().unwrap();
        let host = host();
        let c = codex(&host, home.path());
        // Registered by command (`argus init --register`): kept on connect and on disconnect.
        let stdio = "[mcp_servers.local_graph]\ncommand = \"/u/.local/bin/argus\"\nargs = [\"mcp\"]\n";
        std::fs::write(&c.paths.config, stdio).unwrap();
        assert!(c.status().unwrap().mcp);
        c.connect(false).unwrap();
        c.disconnect().unwrap();
        assert_eq!(std::fs::read_to_string(&c.paths.config).unwrap(), stdio);
        assert!(host.calls().is_empty(), "{:?}", host.calls());

        // A failing `codex mcp add` is reported, not fatal.
        std::fs::write(&c.paths.config, "").unwrap();
        host.answer("codex", vec![Output::new(1, "", "Error: config is locked")]);
        let s = c.connect(false).unwrap();
        assert!(s.connected);
        assert!(s.message.unwrap().contains("config is locked"));

        // No codex anywhere: the command to run is in the message.
        let lonely = FakeHost::new();
        let c = codex(&lonely, home.path());
        std::fs::write(&c.paths.config, "").unwrap();
        let s = c.connect(false).unwrap();
        assert!(s
            .message
            .unwrap()
            .contains("codex mcp add local_graph --url http://127.0.0.1:8787/mcp"));
    }

    #[test]
    fn a_config_that_is_not_toml_is_an_error_and_is_left_alone() {
        let home = tempfile::tempdir().unwrap();
        let host = host();
        let c = codex(&host, home.path());
        std::fs::write(&c.paths.config, "model = \n[x\n").unwrap();
        let f = c.status().unwrap_err();
        assert!(f.error.contains("not valid TOML (line "), "{}", f.error);
        assert!(c.connect(false).is_err());
        assert_eq!(std::fs::read_to_string(&c.paths.config).unwrap(), "model = \n[x\n");
    }

    #[test]
    fn a_line_for_another_port_under_argus_marker_is_argus_line() {
        let text = format!("{MARK}\nopenai_base_url = \"http://127.0.0.1:8790/v1\"\n\n{ORIGINAL}");
        let (out, what) = disconnect_text(&text, 8787).unwrap();
        assert_eq!((out.as_str(), what), (ORIGINAL, Disconnected::Removed));
        let bare = format!("openai_base_url = \"http://127.0.0.1:8790/v1\"\n{ORIGINAL}");
        assert!(matches!(
            disconnect_text(&bare, 8787).unwrap().1,
            Disconnected::NotOurs(_)
        ));
    }
}
