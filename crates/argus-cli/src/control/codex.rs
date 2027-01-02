//! `argus codex status|connect|disconnect`: Codex's model requests through Argus, or back to
//! OpenAI directly, in Codex's `config.toml` (`$CODEX_HOME`, default `~/.codex`).
//!
//! Connecting writes two lines at the very top of the file, as the install script always has:
//! the marker comment and `openai_base_url = "http://127.0.0.1:<port>/v1"`, then a blank line.
//! A top-level key must come before the first `[section]`, so the top is the one place that
//! is always right. Disconnecting removes exactly those lines (under the old lge marker too),
//! so a file Argus added only its lines to comes back byte for byte.
//!
//! An address of the user's is replaced only with `--force`, and then where it stands (a
//! top-level key, so that place is right too): the marker, a comment that keeps the replaced
//! line (`# Argus replaced: openai_base_url = "…"`) and Argus's line take its place.
//! Disconnecting puts that line back as it was. A file from before that comment, and a value
//! over several lines (which one comment cannot keep), loses the line as before; the backup
//! has it.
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
//! The line counts only while Codex uses its built-in `openai` provider and nothing that wins
//! over the user's file sets another address. So the status also reads, and never writes, what
//! else decides that ([`CompanyPaths`]): a `model_provider` (at the top, or in the
//! `[profiles.<name>]` that `profile = "<name>"` selects), `/etc/codex/config.toml` (the user's
//! file wins over it), `/etc/codex/managed_config.toml` and `/etc/codex/requirements.toml`, and
//! the managed preferences `com.openai.codex` a company's device management sets (keys
//! `config_toml_base64` and `requirements_toml_base64`, read with `plutil`). A file that cannot
//! be read is skipped. When the line has no effect, `connect` refuses without `--force`. It has
//! none either where the requirements list the providers that Codex may use. A list of approved
//! MCP servers in the requirements that leaves out `local_graph`, or approves it only at another
//! address than Argus's, is reported too.
//!
//! The graph tools are registered with Codex's own command (`codex mcp add local_graph --url
//! http://127.0.0.1:<port>/mcp`), and removed on disconnect when they point at this daemon.
//! The key `local_graph` never changes: Codex names the tools after it.

use super::codex_skills;
use super::codex_wrap::{self, Done, Switch, WrapStatus};
use super::daemon::{Daemon, Places, DEFAULT_PORT};
use super::host::{write_atomic, Host, System, PLUTIL};
use super::{finish, Failure, Outcome};
use argus_bench::ab::codex_points_at;
use argus_core::codex_setup::{CodexRoute, CodexSetup};
use serde::Serialize;
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};

/// The comment above the line, as Argus writes it.
pub const MARK: &str = "# Model requests go through the local Argus proxy. Remove this line to stop.";
/// The comment installs from before the rename wrote.
pub const LEGACY_MARK: &str = "# Model requests go through the local lge proxy. Remove this line to stop.";
/// Under the marker, the line `connect --force` replaced, as it was; `disconnect` puts it back.
pub const REPLACED: &str = "# Argus replaced: ";
/// Codex's MCP key for the graph tools; the tool names are built from it, so it never changes.
pub const MCP_KEY: &str = "local_graph";
const KEY: &str = "openai_base_url";
/// Codex's built-in provider, the one `openai_base_url` changes the address of.
const OPENAI: &str = "openai";
/// The `approvals_reviewer` that is the user; every other one is a model.
const PERSON: &str = "user";
/// What connecting and disconnecting do not change: a session keeps the address it began with.
const OPEN_SESSIONS: &str = "A Codex session that is open now keeps its old address: type /new in it, or quit it and \
                             go on with codex resume.";
/// What connecting changes for somebody who has chosen no `approvals_reviewer`. It stays their
/// choice: Argus never writes that setting.
const WHO_APPROVES: &str = "Newer versions of Codex (seen in 0.180.0) let an automatic reviewer answer approval \
                            questions, but not through Argus: here Codex asks you. To have the reviewer here too, \
                            choose /permissions in Codex and then \"Approve for me\" for one session, or put \
                            approvals_reviewer = \"auto_review\" at the top of its config.toml for all.";

#[derive(clap::Args)]
pub struct CodexArgs {
    #[command(subcommand)]
    pub cmd: CodexCmd,
    /// Print one JSON object on stdout (for the desktop app and scripts).
    #[arg(long, global = true)]
    pub json: bool,
    /// The daemon's port. Default: the port of ARGUS_DAEMON, else the installed LaunchAgent's, else
    /// that of its last start, else 8787.
    #[arg(long, global = true)]
    pub port: Option<u16>,
}

#[derive(clap::Subcommand)]
pub enum CodexCmd {
    /// Whether Codex sends its model requests through Argus, and the graph tools' registration.
    Status,
    /// Send Codex's model requests through Argus and register the graph tools (MCP local_graph).
    Connect {
        /// Replace an openai_base_url that points somewhere else (the file is backed up first, and
        /// disconnect puts it back), or write the line when another provider or a company setting
        /// means it has no effect.
        #[arg(long)]
        force: bool,
    },
    /// Send Codex's model requests to OpenAI directly again: remove the lines Argus wrote, and
    /// put back an address that connect --force replaced. Also takes the hook of `wrap on` out.
    Disconnect,
    /// Shorten what the commands Codex runs print, before Codex reads it: `on` puts Argus's hook
    /// into Codex's hooks.json, which you then trust in Codex, `off` takes it out.
    Wrap { switch: Switch },
    /// Codex's own list of its skills, in every conversation: `off` takes it out, and with it the
    /// note that there are too many. `$name` still works, and Argus names the skills that fit a
    /// message (see `argus skills`).
    Skills { switch: Switch },
}

/// Codex's config and its backups.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CodexPaths {
    pub config: PathBuf,
    /// `config.toml.before-argus`, made once before the first change.
    pub backup: PathBuf,
    /// `config.toml.before-lge`, made by installs from before the rename; kept and used.
    pub legacy_backup: PathBuf,
    pub hooks: PathBuf,
    /// `hooks.json.before-argus`, made before Argus's hook is added to a file with others.
    pub hooks_backup: PathBuf,
}

impl CodexPaths {
    pub fn new(codex_home: &Path) -> CodexPaths {
        let config = codex_home.join("config.toml");
        let beside = |suffix: &str| codex_home.join(format!("config.toml.{suffix}"));
        let (hooks, hooks_backup) = CodexPaths::hooks_in(codex_home);
        CodexPaths {
            backup: beside("before-argus"),
            legacy_backup: beside("before-lge"),
            config,
            hooks,
            hooks_backup,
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

/// Where Codex reads settings besides the user's `config.toml`: the machine's files, and the
/// managed preferences a company's device management sets. Only ever read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompanyPaths {
    /// `/etc/codex/config.toml`: read before the user's file, which wins over it.
    pub system: PathBuf,
    /// `/etc/codex/managed_config.toml`: wins over the user's file.
    pub managed: PathBuf,
    /// `/etc/codex/requirements.toml`: what Codex must use.
    pub requirements: PathBuf,
    /// The managed preferences `com.openai.codex`, the one that wins first: the user's own, then
    /// the machine's. They win over the files.
    pub preferences: Vec<PathBuf>,
}

impl CompanyPaths {
    /// The places under `root`; the user's own managed preferences when `user` is a plain name.
    pub fn at(root: &Path, user: Option<&str>) -> CompanyPaths {
        let etc = root.join("etc/codex");
        let managed = root.join("Library/Managed Preferences");
        let plist = "com.openai.codex.plist";
        let user = user.filter(|u| !u.is_empty() && !u.contains('/') && !matches!(*u, "." | ".."));
        CompanyPaths {
            system: etc.join("config.toml"),
            managed: etc.join("managed_config.toml"),
            requirements: etc.join("requirements.toml"),
            preferences: user
                .map(|u| managed.join(u).join(plist))
                .into_iter()
                .chain([managed.join(plist)])
                .collect(),
        }
    }

    /// The places on this machine; managed preferences on macOS only.
    pub fn this_machine(user: Option<&str>) -> CompanyPaths {
        let mut paths = CompanyPaths::at(Path::new("/"), user);
        if !cfg!(target_os = "macos") {
            paths.preferences.clear();
        }
        paths
    }
}

/// A setting of Codex's that decides where its model requests go, and where it is set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CodexSetting {
    /// The provider's id (`model_provider`), or the address (`openai_base_url`).
    pub value: String,
    /// The file that sets it, or the managed preference (`<plist> (config_toml_base64)`).
    pub source: String,
    /// Set outside the user's own config.toml: for the whole machine, or by the company.
    pub company: bool,
    /// The profile (`profile = "<name>"`) whose `[profiles.<name>]` sets it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
}

/// `argus codex status` (and connect/disconnect, with `message`).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CodexStatus {
    pub ok: bool,
    pub config: String,
    /// The top-level `openai_base_url` is this daemon (`localhost` or `127.0.0.1`, any final `/`).
    pub connected: bool,
    /// Codex's model requests do go through Argus: Argus's line, and no other provider or company
    /// setting that sends them elsewhere (or the other provider's own address is Argus).
    pub effective: bool,
    pub base_url: Option<String>,
    /// `base_url` when it points somewhere else.
    pub other_url: Option<String>,
    /// `other_url` is Argus's own line, written for another port: `connect --force` points it
    /// at this one.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub other_argus: bool,
    /// `connect --force` keeps the line of `other_url` in a comment, and `disconnect` puts it
    /// back. Not for a value over several lines: then only the backup has it.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub other_kept: bool,
    /// The config has `[mcp_servers.local_graph]`.
    pub mcp: bool,
    pub backup: Option<String>,
    /// The exact lines `connect` writes.
    pub lines: Vec<String>,
    /// The address of the line `connect --force` replaced, which `disconnect` puts back.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub replaced: Option<String>,
    /// The provider Codex uses, when it is not the built-in `openai` one.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<CodexSetting>,
    /// A company's `openai_base_url` that wins over the user's file, when it is not Argus.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub company_url: Option<CodexSetting>,
    /// Why Codex's requests do not go through Argus whatever config.toml says, in plain words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub blocked: Option<String>,
    /// The company's list of approved MCP servers leaves out local_graph, or approves it only
    /// as another server, in plain words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mcp_blocked: Option<String>,
    /// The hook that shortens what commands print (`argus codex wrap on`).
    pub wrap: WrapStatus,
    /// What the person has to look after. After `wrap on`: hooks of theirs that see or change
    /// commands too. After `wrap off` or `disconnect`: hooks of theirs that Codex wants to have
    /// trusted again, or why Argus's stays.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub warning: Option<String>,
    /// After `connect`: what a person has to know now, about sessions that are open and about who
    /// answers approval questions. The message has it too.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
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

/// The line end of `line`: `\r\n`, `\n`, or none at the end of the file.
fn line_end(line: &str) -> &str {
    if line.ends_with("\r\n") {
        "\r\n"
    } else if line.ends_with('\n') {
        "\n"
    } else {
        ""
    }
}

fn is_mark(line: &str) -> bool {
    let line = without_line_end(line);
    line == MARK || line == LEGACY_MARK
}

/// Argus's block above the line that starts at `start`: where its marker starts, and the line it
/// replaced when it keeps one (`--force`), between the marker and the line.
fn block_above(text: &str, start: usize) -> Option<(usize, Option<&str>)> {
    let (from, prev) = previous_line(text, start)?;
    if is_mark(prev) {
        return Some((from, None));
    }
    let kept = without_line_end(prev).strip_prefix(REPLACED)?;
    let (mark, above) = previous_line(text, from)?;
    is_mark(above).then_some((mark, Some(kept)))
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
    url.starts_with("http://127.0.0.1:") && url.ends_with("/v1") && block_above(text, line.start).is_some()
}

/// `text` without the line `line`; with Argus's block above it when there is one, and then,
/// for the block `connect` writes at the top, also the blank line after it.
fn without_line(text: &str, line: &Range<usize>) -> String {
    let (mut from, mut to) = (line.start, line.end);
    if let Some((start, kept)) = block_above(text, from) {
        from = start;
        if kept.is_none() {
            if let Some(blank) = next_line(text, to).filter(|l| l.trim().is_empty()) {
                to += blank.len();
            }
        }
    }
    format!("{}{}", &text[..from], &text[to..])
}

/// `text` with Argus's block in place of the line `line`, keeping that line in a comment so
/// `disconnect` can put it back. `None` when one comment cannot keep it (a value over several
/// lines) or the result would not point at Argus.
fn in_place(text: &str, line: &Range<usize>, port: u16) -> Option<String> {
    let old = &text[line.clone()];
    let ending = line_end(old);
    let kept = &old[..old.len() - ending.len()];
    if kept.contains(['\n', '\r']) {
        return None;
    }
    let eol = if ending.is_empty() { "\n" } else { ending };
    let [mark, argus] = lines(port);
    let new = format!(
        "{}{mark}{eol}{REPLACED}{kept}{eol}{argus}{ending}{}",
        &text[..line.start],
        &text[line.end..]
    );
    codex_points_at(&new, &base(port)).then_some(new)
}

/// What `connect --force` does with a line of `openai_base_url` that is not this daemon's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Replacing {
    /// Argus's own line, written for another port: it is pointed at this port.
    Argus,
    /// Another address: kept in a comment under Argus's marker, and `disconnect` puts it back.
    Kept,
    /// Another address that one comment cannot keep (a value over several lines): only the
    /// backup has it.
    Lost,
}

fn replacing(text: &str, seen: &Seen, port: u16) -> Replacing {
    if is_argus_line(text, seen, port) {
        Replacing::Argus
    } else if seen
        .line
        .as_ref()
        .is_some_and(|line| in_place(text, line, port).is_some())
    {
        Replacing::Kept
    } else {
        Replacing::Lost
    }
}

/// `text` with Argus's block at `line` given back as the line it replaced, and that line's
/// address. `None` when the block keeps no line, or giving it back would not set that address.
fn restore(text: &str, line: &Range<usize>) -> Option<(String, String)> {
    let (from, kept) = block_above(text, line.start)?;
    let kept = kept?;
    let url = read(kept).ok()?.base_url?;
    let ending = line_end(&text[line.clone()]);
    let new = format!("{}{kept}{ending}{}", &text[..from], &text[line.end..]);
    (read(&new).ok()?.base_url? == url).then_some((new, url))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Connected {
    /// It pointed at Argus already; `renamed` when the old lge marker was changed to Argus's.
    Already { renamed: bool },
    /// The lines were added; `replaced` is the address that was there (with --force), and
    /// `kept` says that Argus's block keeps its line for `disconnect`.
    Added { replaced: Option<String>, kept: bool },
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
            return Err(match replacing(text, &seen, port) {
                Replacing::Argus => format!(
                    "it has Argus's line for another port, which sends Codex's model requests to {url}; connect with \
                     --force to point it at port {port}"
                ),
                Replacing::Kept => format!(
                    "it already sends Codex's model requests to {url}; remove that line, or connect with --force \
                     (the file is backed up first, and disconnect puts the line back)"
                ),
                Replacing::Lost => format!(
                    "it already sends Codex's model requests to {url}; remove that line, or connect with --force \
                     (the file is backed up first, but disconnect cannot put this line back, as its value spans \
                     several lines: only the backup keeps it)"
                ),
            });
        }
        let line = seen.line.as_ref().ok_or("cannot find the line of openai_base_url")?;
        if is_argus_line(text, &seen, port) {
            // Argus's own line for another port: first what disconnecting leaves (the line it
            // replaced, when it keeps one), then connected again.
            let (restored, _) = disconnect_text(text, port)?;
            return connect_text(&restored, port, force);
        }
        if let Some(new) = in_place(text, line, port) {
            let replaced = Some(url.clone());
            return Ok((new, Connected::Added { replaced, kept: true }));
        }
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
    Ok((new, Connected::Added { replaced, kept: false }))
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Disconnected {
    Removed,
    /// Argus's block gave back the line it replaced; its address.
    Restored(String),
    /// It points somewhere else; left as it is.
    NotOurs(String),
    Nothing,
}

/// The config without Argus's lines, with the line `connect --force` replaced back in its place.
fn disconnect_text(text: &str, port: u16) -> Result<(String, Disconnected), String> {
    let seen = read(text)?;
    match (&seen.base_url, &seen.line) {
        (Some(_), Some(line)) if is_argus_line(text, &seen, port) => Ok(match restore(text, line) {
            Some((new, url)) => (new, Disconnected::Restored(url)),
            None => (without_line(text, line), Disconnected::Removed),
        }),
        (Some(url), _) => Ok((text.to_string(), Disconnected::NotOurs(url.clone()))),
        _ => Ok((text.to_string(), Disconnected::Nothing)),
    }
}

/// The address of the line Argus's block keeps, when the line of `openai_base_url` is Argus's.
fn kept_address(text: &str, seen: &Seen, port: u16) -> Option<String> {
    let line = seen.line.as_ref().filter(|_| is_argus_line(text, seen, port))?;
    let (_, kept) = block_above(text, line.start)?;
    read(kept?).ok()?.base_url
}

/// Where a settings file stands among the ones Codex reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// `/etc/codex/config.toml`: the user's file wins over it.
    Machine,
    /// The user's `config.toml`.
    User,
    /// Managed config, managed preferences and requirements: they win over the user's file.
    Company,
}

/// What one settings file says about where Codex's requests go, and whether its hooks run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct Says {
    profile: Option<String>,
    model_provider: Option<String>,
    /// `model_provider` of each `[profiles.<name>]`.
    profile_providers: BTreeMap<String, String>,
    /// `base_url` of each `[model_providers.<id>]`.
    provider_urls: BTreeMap<String, String>,
    openai_base_url: Option<String>,
    /// In requirements: the ids in `allowed_model_providers`, after the provider that a
    /// `[gateway]` adds to them.
    allowed_providers: Option<Vec<String>>,
    /// The names under `mcp_servers` (in requirements: the approved list); `None` without it.
    mcp_servers: Option<Vec<String>>,
    /// In requirements: `[mcp_servers.local_graph.identity]`, the only server Codex then allows
    /// under that name.
    graph_identity: Option<Identity>,
    /// `[features] hooks`.
    pub(super) hooks: Option<bool>,
    /// By `approval_policy`, Codex asks before commands also where its sandbox would do.
    pub(super) asks_first: Option<bool>,
    /// `model_auto_compact_token_limit`.
    compact_limit: Option<u64>,
    /// `approvals_reviewer`: who answers Codex's questions, [`PERSON`] or a model.
    reviewer: Option<String>,
    /// `approvals_reviewer` of each `[profiles.<name>]`.
    profile_reviewers: BTreeMap<String, String>,
    /// In requirements: `allowed_approvals_reviewers`.
    reviewers: Option<Vec<String>>,
}

/// How requirements name the one MCP server they approve under a name.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Identity {
    Url(String),
    Command(String),
}

/// What `text` says; `None` when it is not TOML.
fn says(text: &str) -> Option<Says> {
    let doc = toml_edit::Document::parse(text).ok()?;
    let top = doc.as_table();
    let string = |key: &str| top.get(key).and_then(|v| v.as_str()).map(str::to_string);
    let identity = top
        .get("mcp_servers")
        .and_then(|t| t.as_table_like())
        .and_then(|t| t.get(MCP_KEY))
        .and_then(|entry| entry.as_table_like())
        .and_then(|entry| entry.get("identity"))
        .and_then(|identity| identity.as_table_like());
    let identity = identity.and_then(|identity| {
        let field = |key: &str| identity.get(key).and_then(|v| v.as_str()).map(str::to_string);
        field("url")
            .map(Identity::Url)
            .or_else(|| field("command").map(Identity::Command))
    });
    // Requirements may call the table `feature_requirements`, and the switch has an older name.
    let features = top.get("features").or_else(|| top.get("feature_requirements"));
    let features = features.and_then(|t| t.as_table_like());
    let feature = |key: &str| features.and_then(|t| t.get(key)).and_then(|v| v.as_bool());
    let each = |key: &str, field: &str| -> BTreeMap<String, String> {
        let Some(table) = top.get(key).and_then(|t| t.as_table_like()) else {
            return BTreeMap::new();
        };
        table
            .iter()
            .filter_map(|(name, item)| {
                let value = item.as_table_like()?.get(field)?.as_str()?;
                Some((name.to_string(), value.to_string()))
            })
            .collect()
    };
    let list = |key: &str| -> Option<Vec<String>> {
        let items = top.get(key)?.as_array()?.iter();
        Some(items.filter_map(|item| item.as_str()).map(str::to_string).collect())
    };
    let mut allowed_providers = list("allowed_model_providers");
    if top.contains_key("gateway") {
        allowed_providers
            .get_or_insert_default()
            .insert(0, "gateway".to_string());
    }
    Some(Says {
        profile: string("profile"),
        model_provider: string("model_provider"),
        profile_providers: each("profiles", "model_provider"),
        provider_urls: each("model_providers", "base_url"),
        openai_base_url: string(KEY),
        allowed_providers,
        mcp_servers: top
            .get("mcp_servers")
            .and_then(|t| t.as_table_like())
            .map(|t| t.iter().map(|(name, _)| name.to_string()).collect()),
        graph_identity: identity,
        hooks: feature("hooks").or_else(|| feature("codex_hooks")),
        asks_first: top
            .get("approval_policy")
            .map(|policy| !matches!(policy.as_str(), Some("on-request" | "on-failure" | "never"))),
        compact_limit: top
            .get("model_auto_compact_token_limit")
            .and_then(|limit| u64::try_from(limit.as_integer()?).ok()),
        reviewer: string("approvals_reviewer"),
        profile_reviewers: each("profiles", "approvals_reviewer"),
        reviewers: list("allowed_approvals_reviewers"),
    })
}

/// One settings file Codex reads, or a managed preference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Layer {
    /// The file, or `<plist> (<key>)`.
    pub(super) source: String,
    pub(super) kind: Kind,
    says: Says,
}

/// The value of the last of `layers` that sets it (the one that wins), with that layer.
pub(super) fn last_set<'a, T>(
    layers: &'a [Layer],
    pick: impl Fn(&'a Says) -> Option<&'a T>,
) -> Option<(&'a T, &'a Layer)> {
    layers
        .iter()
        .rev()
        .find_map(|layer| pick(&layer.says).map(|value| (value, layer)))
}

/// Where Codex's model requests go, as its settings decide.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Route {
    provider: Option<CodexSetting>,
    company_url: Option<CodexSetting>,
    /// They reach the daemon.
    through_argus: bool,
    blocked: Option<String>,
    mcp_blocked: Option<String>,
}

/// Who sets a provider, for a sentence: "set by your company (/etc/codex/requirements.toml)".
fn set_by(layer: &Layer, profile: Option<&String>) -> String {
    let source = &layer.source;
    let of = profile.map(|p| format!("of the profile '{p}', ")).unwrap_or_default();
    match (layer.kind, profile) {
        (Kind::User, Some(p)) => format!("of the profile '{p}' ({source})"),
        (Kind::User, None) => format!("(model_provider in {source})"),
        (Kind::Machine, _) => format!("{of}set for every user of this Mac ({source})"),
        (Kind::Company, _) => format!("{of}set by your company ({source})"),
    }
}

/// Why Codex does not start the graph tools when the requirements approve `local_graph` only as
/// another server than the one registered (`registered`, else the one `connect` registers,
/// `ours`). Two commands are not compared: how Codex matches them is not known here.
fn other_identity(layer: &Layer, registered: Option<&Mcp>, ours: &str) -> Option<String> {
    let want = layer.says.graph_identity.as_ref()?;
    let have = match registered {
        Some(Mcp::Url(url)) => Some(url.as_str()),
        Some(Mcp::Other) => None,
        None => Some(ours),
    };
    let differs = match (want, have) {
        (Identity::Url(want), Some(have)) => norm(want) != norm(have),
        (Identity::Url(_), None) | (Identity::Command(_), Some(_)) => true,
        (Identity::Command(_), None) => false,
    };
    let want = match want {
        Identity::Url(url) => format!("at {url}"),
        Identity::Command(command) => format!("as the command '{command}'"),
    };
    let have = have.map_or("registered as a command".to_string(), |url| format!("at {url}"));
    differs.then(|| {
        format!(
            "Your company allows the MCP server {MCP_KEY} only {want} ({}), but Argus's graph tools are {have}, so \
             Codex does not use them.",
            layer.source
        )
    })
}

/// Where Codex's requests go to: `layers` in the order Codex reads them and `requirements`, the
/// last one of each wins. Codex's provider is the one the requirements enforce, else the one of
/// the selected profile, else `model_provider`, else the first that the requirements allow, else
/// `openai`. `registered`: how the user's config registers the graph tools.
fn route(layers: &[Layer], requirements: &[Layer], daemon: &str, registered: Option<&Mcp>) -> Route {
    let at_argus = |url: &str| norm(url) == norm(&format!("{daemon}/v1"));
    // With a list of the providers that are allowed, newer versions of Codex take an address
    // only from the requirements. 0.160 passes over the list, but to say "not through Argus"
    // there is the smaller mistake.
    let allowed = last_set(requirements, |s| s.allowed_providers.as_ref());
    let addresses: &[Layer] = if allowed.is_some() { &[] } else { layers };
    let profile = last_set(layers, |s| s.profile.as_ref()).map(|(name, _)| name);
    let provider = last_set(requirements, |s| s.model_provider.as_ref())
        .map(|(id, layer)| (id, layer, None))
        .or_else(|| {
            let name = profile?;
            last_set(layers, |s| s.profile_providers.get(name)).map(|(id, layer)| (id, layer, Some(name)))
        })
        .or_else(|| last_set(layers, |s| s.model_provider.as_ref()).map(|(id, layer)| (id, layer, None)))
        .or_else(|| allowed.and_then(|(ids, layer)| Some((ids.first()?, layer, None))));
    let mut route = Route::default();
    if let Some((id, layer, profile)) = provider.filter(|(id, ..)| id.as_str() != OPENAI) {
        let url = last_set(requirements, |s| s.provider_urls.get(id))
            .or_else(|| last_set(addresses, |s| s.provider_urls.get(id)));
        route.through_argus = url.is_some_and(|(url, _)| at_argus(url));
        if !route.through_argus {
            route.blocked = Some(format!(
                "Codex uses the provider '{id}' {}, so its requests do not go through Argus.",
                set_by(layer, profile)
            ));
        }
        route.provider = Some(CodexSetting {
            value: id.clone(),
            source: layer.source.clone(),
            company: layer.kind != Kind::User,
            profile: profile.cloned(),
        });
    } else if let Some((url, layer)) = last_set(addresses, |s| s.openai_base_url.as_ref()) {
        route.through_argus = at_argus(url);
        if layer.kind == Kind::Company && !route.through_argus {
            route.blocked = Some(format!(
                "Your company sets Codex's model address to {url} ({}), which wins over config.toml, so its \
                 requests do not go through Argus.",
                layer.source
            ));
            route.company_url = Some(CodexSetting {
                value: url.clone(),
                source: layer.source.clone(),
                company: true,
                profile: None,
            });
        }
    }
    if let Some((_, layer)) = allowed.filter(|_| !route.through_argus) {
        route.blocked = Some(format!(
            "Your company decides which model providers Codex uses ({}), so its requests do not go through Argus.",
            layer.source
        ));
    }
    route.mcp_blocked = match last_set(requirements, |s| s.mcp_servers.as_ref()) {
        Some((names, layer)) if names.is_empty() => Some(format!(
            "Your company turns off every MCP server in Codex ({}), so Codex does not use Argus's graph tools \
             ({MCP_KEY}).",
            layer.source
        )),
        Some((names, layer)) if !names.iter().any(|n| n == MCP_KEY) => Some(format!(
            "Your company allows only the MCP servers it lists ({}), and {MCP_KEY} is not one of them, so Codex does \
             not use Argus's graph tools.",
            layer.source
        )),
        Some((_, layer)) => other_identity(layer, registered, &format!("{daemon}/mcp")),
        None => None,
    };
    route
}

/// Who answers Codex's questions by its settings: `approvals_reviewer` of the chosen profile,
/// else the one at the top.
fn reviewer(layers: &[Layer]) -> Option<&String> {
    let profile = last_set(layers, |s| s.profile.as_ref()).map(|(name, _)| name);
    let chosen = profile
        .and_then(|name| last_set(layers, |s| s.profile_reviewers.get(name)))
        .or_else(|| last_set(layers, |s| s.reviewer.as_ref()));
    chosen.map(|(reviewer, _)| reviewer)
}

/// Whether a model answers what Codex asks in `dir`, by the user's settings, the company's, or
/// those of a project that Codex trusts.
pub fn model_reviews_in(dir: &Path) -> bool {
    let home = argus_usage::codex_home();
    let of_all = Places::detect().is_ok_and(|here| Codex::here(&here, DEFAULT_PORT).setup().model_reviews);
    of_all || argus_projects::trusts(&home, dir) == Some(true) && argus_projects::model_reviews(dir)
}

/// Whether a model answers Codex's questions in place of the user: the settings choose one, or
/// the company allows nobody else.
fn model_reviews(layers: &[Layer], requirements: &[Layer]) -> bool {
    let is_model = |reviewer: &String| reviewer != PERSON;
    let allowed = last_set(requirements, |s| s.reviewers.as_ref());
    let allows = |model: bool| allowed.is_none_or(|(all, _)| all.iter().any(|one| is_model(one) == model));
    allows(true) && (reviewer(layers).is_some_and(is_model) || !allows(false))
}

/// Standard base64, as a managed preference holds TOML; spaces and line ends are skipped.
fn base64(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0u32);
    for c in text.bytes().filter(|c| !c.is_ascii_whitespace()) {
        let value = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => return None,
        };
        acc = (acc << 6) | u32::from(value);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

fn path_text(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

/// Codex's config, for the daemon on one port.
pub struct Codex<'a> {
    pub host: &'a dyn Host,
    pub paths: CodexPaths,
    /// Where else Codex reads its settings; only read.
    pub company: CompanyPaths,
    pub port: u16,
    /// The `argus` Codex starts for its hook.
    pub program: PathBuf,
    /// A folder of Argus's, where the hook writes down what it finds out about each session.
    pub noted: PathBuf,
}

impl Codex<'_> {
    pub(super) fn fail(&self, why: impl std::fmt::Display) -> Failure {
        Failure::new(format!("{}: {why}", self.paths.config.display()))
    }

    pub(super) fn read_text(&self) -> Outcome<String> {
        match std::fs::read_to_string(&self.paths.config) {
            Ok(text) => Ok(text),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            Err(e) => Err(self.fail(format!("cannot read it: {e}"))),
        }
    }

    /// The TOML a managed preference holds in `key` (base64), from the first preference file that
    /// has it, and where it is. `plutil` reads the file, binary or not.
    fn preference(&self, key: &str) -> Option<(String, String)> {
        self.company.preferences.iter().find_map(|plist| {
            let text = self.in_plist(plist, key)??;
            Some((format!("{} ({key})", plist.display()), text))
        })
    }

    /// What every preference file holds in `key`; `None` in the list for one that cannot be read.
    pub(super) fn preferences(&self, key: &str) -> Vec<Option<String>> {
        let files = self.company.preferences.iter();
        files.filter_map(|plist| self.in_plist(plist, key)).collect()
    }

    /// The TOML in `key` of one preference file: `None` when the file or the key is not there,
    /// `Some(None)` when it cannot be read.
    fn in_plist(&self, plist: &Path, key: &str) -> Option<Option<String>> {
        if !plist.exists() {
            return None;
        }
        let mut args: Vec<String> = ["-extract", key, "raw", "-o", "-"].map(String::from).to_vec();
        args.push(path_text(plist));
        let out = self.host.run(PLUTIL, &args, None);
        if !out.ok() {
            let no_key = [&out.stdout, &out.stderr]
                .iter()
                .any(|t| t.contains("No value at that key path"));
            return (!no_key).then_some(None);
        }
        Some(base64(out.stdout.trim()).and_then(|bytes| String::from_utf8(bytes).ok()))
    }

    /// The settings Codex reads, with the user's file (`text`) in its place: the layers, in the
    /// order Codex reads them, and the requirements, the last of each wins. A file that cannot be
    /// read or is not TOML is left out.
    pub(super) fn layers(&self, text: &str) -> (Vec<Layer>, Vec<Layer>) {
        let file = |path: &Path, kind| {
            let says = says(&std::fs::read_to_string(path).ok()?)?;
            Some(Layer {
                source: path_text(path),
                kind,
                says,
            })
        };
        let preference = |key: &str| {
            let (source, text) = self.preference(key)?;
            Some(Layer {
                source,
                kind: Kind::Company,
                says: says(&text)?,
            })
        };
        let user = says(text).map(|says| Layer {
            source: path_text(&self.paths.config),
            kind: Kind::User,
            says,
        });
        let layers = [
            file(&self.company.system, Kind::Machine),
            user,
            file(&self.company.managed, Kind::Company),
            preference("config_toml_base64"),
        ];
        let requirements = [
            file(&self.company.requirements, Kind::Company),
            preference("requirements_toml_base64"),
        ];
        (
            layers.into_iter().flatten().collect(),
            requirements.into_iter().flatten().collect(),
        )
    }

    fn report(&self, text: &str) -> Outcome<CodexStatus> {
        let seen = read(text).map_err(|e| self.fail(e))?;
        let connected = codex_points_at(text, &base(self.port));
        let (layers, requirements) = self.layers(text);
        let route = route(&layers, &requirements, &base(self.port), seen.mcp.as_ref());
        let other = (seen.base_url.is_some() && !connected).then(|| replacing(text, &seen, self.port));
        Ok(CodexStatus {
            ok: true,
            config: path_text(&self.paths.config),
            connected,
            effective: route.through_argus,
            replaced: kept_address(text, &seen, self.port),
            other_argus: other == Some(Replacing::Argus),
            other_kept: other == Some(Replacing::Kept),
            base_url: seen.base_url.clone(),
            other_url: seen.base_url.filter(|_| !connected),
            mcp: seen.mcp.is_some(),
            backup: self.paths.backup_in_use().map(path_text),
            lines: lines(self.port).to_vec(),
            provider: route.provider,
            company_url: route.company_url,
            blocked: route.blocked,
            mcp_blocked: route.mcp_blocked,
            wrap: self.wrap_status(text, &layers, &requirements),
            warning: None,
            next: None,
            message: None,
        })
    }

    pub fn status(&self) -> Outcome<CodexStatus> {
        self.report(&self.read_text()?)
    }

    /// What the daemon has to know before it starts Codex itself. A config that
    /// cannot be read says nothing: Codex then does not start with it either.
    pub fn setup(&self) -> CodexSetup {
        let text = self.read_text().unwrap_or_default();
        let (layers, requirements) = self.layers(&text);
        let limit = last_set(&layers, |s| s.compact_limit.as_ref());
        let compact_limit = limit.map(|(tokens, layer)| (*tokens, layer.source.clone()));
        let route = match self.report(&text) {
            Ok(status) if status.effective => CodexRoute::Through,
            Ok(CodexStatus { blocked: Some(why), .. }) => CodexRoute::Elsewhere(why),
            Ok(CodexStatus {
                other_url: Some(url),
                other_argus: false,
                config,
                ..
            }) => CodexRoute::Elsewhere(format!(
                "Codex's model address is {url} ({config}), so its requests do not go through Argus."
            )),
            _ => CodexRoute::Open,
        };
        CodexSetup {
            route,
            compact_limit,
            model_reviews: model_reviews(&layers, &requirements),
        }
    }

    /// Copy the config, which holds `text`, to `config.toml.before-argus` unless a backup exists
    /// (or there is no config). When an address is `replaced`, a backup with other text is not
    /// enough: the copy then gets the next free name.
    pub(super) fn back_up(&self, text: &str, replaced: bool) -> Outcome<Option<PathBuf>> {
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

    pub(super) fn write(&self, text: &str) -> Outcome<()> {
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

    /// Connect Codex to the daemon. Refused, with nothing written, when another provider or a
    /// company setting means the line would have no effect, unless `force`; `force` also
    /// replaces another address.
    pub fn connect(&self, force: bool) -> Outcome<CodexStatus> {
        let text = self.read_text()?;
        let before = self.report(&text);
        let blocked = before.as_ref().ok().and_then(|s| s.blocked.clone());
        if let (Some(why), Ok(state), false) = (&blocked, &before, force) {
            return Err(Failure::new(format!(
                "{why} Connecting would not change that, so nothing was written. To write Argus's line anyway, run \
                 it again with --force."
            ))
            .with_state(state));
        }
        let (new, what) = connect_text(&text, self.port, force).map_err(|e| {
            let failure = self.fail(e);
            match &before {
                Ok(state) => failure.with_state(state),
                Err(_) => failure,
            }
        })?;
        // With --force past a provider or a company setting: what was done, and that it does nothing.
        let no_effect = |done: String| match &blocked {
            Some(why) => format!("{done}, but it has no effect: {}", why.trim_end_matches('.')),
            None => done,
        };
        let mut notes = Vec::new();
        match &what {
            Connected::Already { renamed } => notes.push(match &blocked {
                Some(_) => no_effect("Argus's line was in Codex's config.toml already".to_string()),
                None => format!(
                    "Codex already sends its model requests through Argus{}",
                    if *renamed { " (its comment now says Argus)" } else { "" }
                ),
            }),
            Connected::Added { replaced, kept } => {
                let backup = self.back_up(&text, replaced.is_some())?;
                let instead = match (replaced, kept) {
                    (Some(url), true) => format!(" in place of {url} (argus codex disconnect puts it back)"),
                    (Some(url), false) => format!(" in place of {url}"),
                    (None, _) => String::new(),
                };
                notes.push(match &blocked {
                    Some(_) => no_effect(format!("Argus's line is in Codex's config.toml now{instead}")),
                    None => format!("Codex now sends its model requests through Argus{instead}"),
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
        notes.extend(
            status
                .mcp_blocked
                .as_ref()
                .map(|why| why.trim_end_matches('.').to_string()),
        );
        let mut message = notes.join("; ");
        if let (Connected::Added { replaced, .. }, None) = (&what, &blocked) {
            let (layers, requirements) = self.layers(&new);
            let allowed = last_set(&requirements, |s| s.reviewers.as_ref());
            let asks_now = replaced.is_none() && reviewer(&layers).is_none() && allowed.is_none();
            let next = match asks_now {
                true => format!("{OPEN_SESSIONS} {WHO_APPROVES}"),
                false => OPEN_SESSIONS.to_string(),
            };
            message = format!("{message}. {next}");
            status.next = Some(next);
        }
        status.message = Some(message);
        Ok(status)
    }

    pub fn disconnect(&self) -> Outcome<CodexStatus> {
        // The hook first: it goes also when config.toml cannot be read.
        let hook = self.wrap_off_too();
        let failed = |mut e: Failure| {
            if let Some(hook) = &hook {
                e.error = format!("{}. {}", e.error.trim_end_matches('.'), hook.text());
            }
            e
        };
        let text = self.read_text().map_err(failed)?;
        let (new, what) = disconnect_text(&text, self.port).map_err(|e| failed(self.fail(e)))?;
        // Without Argus nobody names a skill, so Codex lists them again.
        let listed = codex_skills::put_back(&new);
        let skills = listed
            .is_some()
            .then(|| "Codex lists its skills itself again".to_string());
        let new = listed.unwrap_or(new);
        if new != text {
            self.write(&new).map_err(failed)?;
        }
        // Before the status, which says whether they are still there.
        let unregistered = self.unregister_mcp(&new);
        let mut status = self.status()?;
        // When another provider or a company setting decides where Codex's requests go (`blocked`,
        // or a provider whose own address is Argus), Argus's line had no effect and the line put
        // back has none either: the note says what changed in the file, and the status the rest.
        let elsewhere = status.blocked.is_some() || status.effective;
        let is_over = !elsewhere && matches!(what, Disconnected::Removed | Disconnected::Restored(_));
        let note = match (what, elsewhere) {
            (Disconnected::Removed, false) => "Codex sends its model requests to OpenAI directly again".to_string(),
            (Disconnected::Restored(url), false) => {
                format!("Codex sends its model requests to {url} again, as before Argus")
            }
            (Disconnected::NotOurs(url), false) => {
                format!("Codex sends its model requests to {url}, not through Argus: left as it is")
            }
            (Disconnected::Removed, true) => {
                "Argus's line, which had no effect, is out of Codex's config.toml".to_string()
            }
            (Disconnected::Restored(url), true) => format!(
                "Argus's line, which had no effect, is out of Codex's config.toml, and the line with {url} is back \
                 in its place"
            ),
            (Disconnected::NotOurs(_), true) => "Codex's config.toml has no line of Argus's: left as it is".to_string(),
            (Disconnected::Nothing, _) => "Codex was not connected to Argus".to_string(),
        };
        let said = hook.as_ref().map(Done::text);
        let notes: Vec<String> = std::iter::once(note)
            .chain(skills)
            .chain(unregistered)
            .chain(said)
            .collect();
        let mut message = notes.join("; ");
        if is_over {
            message = format!("{}. {OPEN_SESSIONS}", message.trim_end_matches('.'));
        }
        status.message = Some(message);
        status.warning = hook.and_then(|hook| hook.warning);
        Ok(status)
    }

    /// `argus codex wrap on|off`.
    pub fn wrap(&self, switch: Switch) -> Outcome<CodexStatus> {
        let done = match switch {
            // Nothing is written beside a config.toml that cannot be read.
            Switch::On => self.read_text().and_then(|config| {
                read(&config).map_err(|e| self.fail(e))?;
                self.wrap_on(&config)
            }),
            Switch::Off => self
                .wrap_off()
                .map(|done| done.unwrap_or_else(|| Done::said("Codex does not have Argus's hook"))),
        };
        match (done, self.status()) {
            (Ok(done), Ok(mut status)) => {
                status.message = Some(done.text());
                status.warning = done.warning;
                Ok(status)
            }
            (Ok(done), Err(failure)) => Err(Failure::new(format!("{}. But {}", done.text(), failure.error))),
            (Err(failure), Ok(status)) => Err(failure.with_state(&status)),
            (Err(failure), Err(_)) => Err(failure),
        }
    }
}

/// For a person.
pub fn render(s: &CodexStatus) -> String {
    let mut out = String::new();
    if let Some(message) = &s.message {
        out.push_str(message);
        out.push('\n');
    }
    match (&s.blocked, &s.base_url, s.connected) {
        (Some(why), _, connected) => {
            out.push_str(why);
            out.push('\n');
            if connected {
                out.push_str("Argus's line in config.toml has no effect (argus codex disconnect removes it)\n");
            }
        }
        (None, _, false) if s.effective => {
            let provider = s
                .provider
                .as_ref()
                .map_or(String::new(), |p| format!(" (its provider '{}')", p.value));
            out.push_str(&format!("Codex sends its model requests through Argus{provider}\n"));
        }
        (None, Some(url), true) => out.push_str(&format!("Codex sends its model requests through Argus ({url})\n")),
        (None, Some(url), false) => out.push_str(&format!("Codex sends its model requests to {url}\n")),
        (None, None, _) => out.push_str("Codex sends its model requests to OpenAI directly (argus codex connect)\n"),
    }
    if let Some(replaced) = &s.replaced {
        out.push_str(&format!("Disconnecting puts back: {replaced}\n"));
    }
    out.push_str(&format!(
        "Graph tools (MCP {MCP_KEY}): {}\n",
        if s.mcp { "registered" } else { "not registered" },
    ));
    if let Some(why) = &s.mcp_blocked {
        out.push_str(why);
        out.push('\n');
    }
    out.push_str(&codex_wrap::render(&s.wrap));
    out.push('\n');
    out.push_str(&format!("Config: {}\n", s.config));
    if let Some(backup) = &s.backup {
        out.push_str(&format!("Backup from before Argus: {backup}\n"));
    }
    out
}

impl Codex<'static> {
    /// Codex on this machine, for the daemon on `port`.
    pub fn here(places: &Places, port: u16) -> Codex<'static> {
        Codex::with_home(places, &argus_usage::codex_home(), port)
    }

    /// The same with its home at `codex_home`.
    pub fn with_home(places: &Places, codex_home: &Path, port: u16) -> Codex<'static> {
        // The user's own managed preferences are under their login name.
        let user = std::env::var("USER")
            .ok()
            .filter(|u| !u.is_empty())
            .or_else(|| places.home.file_name().map(|n| n.to_string_lossy().to_string()));
        Codex {
            host: &System,
            paths: CodexPaths::new(codex_home),
            company: CompanyPaths::this_machine(user.as_deref()),
            port,
            program: codex_wrap::program(&places.home, &places.binary),
            noted: places.data.join("codex-sessions"),
        }
    }
}

/// `argus codex ...`.
pub fn run(args: &CodexArgs) -> anyhow::Result<()> {
    let env = std::env::var("ARGUS_DAEMON").ok();
    let outcome = Places::detect().and_then(|places| {
        let port = Daemon::new(&System, places.clone(), args.port, env.as_deref())
            .target
            .port;
        let codex = Codex::here(&places, port);
        match &args.cmd {
            CodexCmd::Status => codex.status(),
            CodexCmd::Connect { force } => codex.connect(*force),
            CodexCmd::Disconnect => codex.disconnect(),
            CodexCmd::Wrap { switch } => codex.wrap(*switch),
            CodexCmd::Skills { switch } => codex.skills(*switch),
        }
    });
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
            // A made-up machine under the test's folder: the real /etc/codex is never read.
            company: CompanyPaths::at(&home.join("machine"), Some("dev")),
            port: 8787,
            program: PathBuf::from("/Users/dev/.local/bin/argus"),
            noted: home.join("argus/codex-sessions"),
        }
    }

    #[test]
    fn the_instructions_call_the_tools_by_the_key_they_are_registered_with() {
        let call = format!("`tools.mcp__{MCP_KEY}__search_code_context(");
        assert!(argus_mcp::INSTRUCTIONS_FOR_CODEX.contains(&call));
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
    fn connecting_says_who_answers_codex_s_questions_from_now_on() {
        let says_it = |config: &str, managed: &str, requirements: &str, force: bool| {
            let home = tempfile::tempdir().unwrap();
            let host = host();
            let c = codex(&host, home.path());
            std::fs::create_dir_all(c.company.requirements.parent().unwrap()).unwrap();
            std::fs::write(&c.paths.config, config).unwrap();
            std::fs::write(&c.company.managed, managed).unwrap();
            std::fs::write(&c.company.requirements, requirements).unwrap();
            let status = c.connect(force).unwrap();
            let message = status.message.unwrap();
            let next = status.next.unwrap_or_default();
            assert_eq!(next.contains(WHO_APPROVES), message.contains(WHO_APPROVES));
            // A session that is open notices neither this nor the end of it.
            assert_eq!(next.starts_with(OPEN_SESSIONS), status.blocked.is_none());
            assert!(message.ends_with(&next), "{message}");
            let written = std::fs::read_to_string(&c.paths.config).unwrap();
            assert_eq!(
                written.contains("approvals_reviewer"),
                config.contains("approvals_reviewer")
            );
            // Not again when it is connected already.
            assert_eq!(c.connect(false).unwrap().next, None);
            message.contains(WHO_APPROVES)
        };
        assert!(says_it("", "", "", false) && says_it(ORIGINAL, "", "", false));
        for chosen in ["user", "auto_review"] {
            let chosen = format!("approvals_reviewer = \"{chosen}\"\n");
            assert!(!says_it(&chosen, "", "", false) && !says_it("", &chosen, "", false));
            // The profile that is chosen counts, and no other one.
            let profile = |name: &str| format!("profile = \"{name}\"\n[profiles.work]\n{chosen}");
            assert!(!says_it(&profile("work"), "", "", false) && says_it(&profile("home"), "", "", false));
        }
        assert!(!says_it("", "", "allowed_approvals_reviewers = [\"user\"]\n", false));
        // Codex asked there already, as it did not talk to OpenAI directly.
        let gateway = "openai_base_url = \"https://gateway.example.com/v1\"\n";
        assert!(!says_it(gateway, "", "", true));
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
                "effective",
                "base_url",
                "other_url",
                "mcp",
                "backup",
                "lines",
                "wrap"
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
        assert!(s.connected && s.effective);
        let message = s.message.unwrap();
        assert!(
            message.contains("in place of https://gw.example/v1 (argus codex disconnect puts it back)"),
            "{message}"
        );
        assert_eq!(s.replaced.as_deref(), Some("https://gw.example/v1"));
        assert_eq!(std::fs::read_to_string(&c.paths.backup).unwrap(), text);
        // Where the line stood, with the line kept under the marker; nothing else moves.
        let now = std::fs::read_to_string(&c.paths.config).unwrap();
        assert_eq!(
            now,
            text.replace(
                "openai_base_url = \"https://gw.example/v1\" # note\n",
                &format!("{MARK}\n{REPLACED}openai_base_url = \"https://gw.example/v1\" # note\n{LINE}\n")
            )
        );
        // Disconnecting puts the line back.
        let s = c.disconnect().unwrap();
        assert!(s.message.unwrap().contains("to https://gw.example/v1 again"));
        assert_eq!(std::fs::read_to_string(&c.paths.config).unwrap(), text);
        assert_eq!(s.other_url.as_deref(), Some("https://gw.example/v1"));
        assert!(s.replaced.is_none());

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

    #[cfg(unix)]
    #[test]
    fn a_replaced_line_comes_back_byte_for_byte() {
        for original in [
            format!("openai_base_url = \"https://gateway.example.com/v1\"\n{ORIGINAL}"),
            "model = 1\r\n# from IT\r\nopenai_base_url = 'https://gw.example/v1' # gateway\r\n[a]\r\nb = 2\r\n"
                .to_string(),
            "model = 1\nopenai_base_url = \"https://gw.example/v1\"".to_string(),
            "\u{feff}openai_base_url = \"https://gw.example/v1\"\nmodel = 1\n".to_string(),
            "  openai_base_url   =   \"https://gw.example/v1\"\t# spaced\n\nmodel = 1\n".to_string(),
        ] {
            let home = tempfile::tempdir().unwrap();
            let host = host();
            let c = codex(&host, home.path());
            write_private(&c.paths.config, &original);
            assert!(c.connect(false).is_err(), "{original:?}");
            let s = c.connect(true).unwrap();
            assert!(s.connected && s.effective, "{original:?}");
            let now = std::fs::read_to_string(&c.paths.config).unwrap();
            let kept = now.lines().find(|l| l.starts_with(REPLACED)).unwrap_or_default();
            assert!(kept.contains("gw") || kept.contains("gateway"), "{now:?}");
            assert_eq!(mode(&c.paths.config), 0o600);
            // Connecting again changes nothing.
            assert!(c.connect(false).unwrap().message.unwrap().contains("already"));
            assert_eq!(std::fs::read_to_string(&c.paths.config).unwrap(), now);

            let s = c.disconnect().unwrap();
            assert!(!s.connected && s.other_url.is_some());
            assert_eq!(
                std::fs::read_to_string(&c.paths.config).unwrap(),
                original,
                "{original:?}"
            );
            assert_eq!(mode(&c.paths.config), 0o600);
        }
    }

    #[test]
    fn a_value_over_several_lines_is_replaced_at_the_top_as_before() {
        let home = tempfile::tempdir().unwrap();
        let host = host();
        let c = codex(&host, home.path());
        let text = "openai_base_url = \"\"\"\nhttps://gw.example/v1\"\"\"\nmodel = 1\n";
        std::fs::write(&c.paths.config, text).unwrap();
        let s = c.connect(true).unwrap();
        assert!(s.connected && s.replaced.is_none());
        let message = s.message.unwrap();
        assert!(!message.contains("puts it back"), "{message}");
        assert_eq!(
            std::fs::read_to_string(&c.paths.config).unwrap(),
            format!("{MARK}\n{LINE}\n\nmodel = 1\n")
        );
        // The backup has it; disconnecting removes Argus's lines only.
        assert_eq!(std::fs::read_to_string(&c.paths.backup).unwrap(), text);
        c.disconnect().unwrap();
        assert_eq!(std::fs::read_to_string(&c.paths.config).unwrap(), "model = 1\n");
    }

    #[test]
    fn another_port_keeps_the_replaced_line() {
        let home = tempfile::tempdir().unwrap();
        let host = host();
        let original = format!("openai_base_url = \"https://gw.example/v1\"\n{ORIGINAL}");
        let c = codex(&host, home.path());
        std::fs::write(&c.paths.config, &original).unwrap();
        c.connect(true).unwrap();
        let other = Codex {
            port: 8790,
            ..codex(&host, home.path())
        };
        assert!(
            other.connect(false).is_err(),
            "another address needs --force, as before"
        );
        let s = other.connect(true).unwrap();
        assert_eq!(s.replaced.as_deref(), Some("https://gw.example/v1"));
        let now = std::fs::read_to_string(&c.paths.config).unwrap();
        assert_eq!(now.matches(MARK).count(), 1, "{now}");
        assert!(now.contains("127.0.0.1:8790/v1"), "{now}");
        other.disconnect().unwrap();
        assert_eq!(std::fs::read_to_string(&c.paths.config).unwrap(), original);
    }

    #[test]
    fn the_refusal_promises_a_line_back_only_when_disconnect_gives_it() {
        let home = tempfile::tempdir().unwrap();
        let host = host();
        let c = codex(&host, home.path());
        let refusal = |text: &str| {
            std::fs::write(&c.paths.config, text).unwrap();
            let status = c.status().unwrap();
            let error = c.connect(false).unwrap_err().error;
            assert_eq!(std::fs::read_to_string(&c.paths.config).unwrap(), text);
            (status, error)
        };

        // A line one comment keeps.
        let (s, error) = refusal("openai_base_url = \"https://gw.example/v1\"\n");
        assert!((s.other_kept, s.other_argus) == (true, false), "{s:?}");
        assert!(error.contains("disconnect puts the line back"), "{error}");

        // A value over several lines: only the backup keeps it, and the refusal says so.
        let several = "openai_base_url = \"\"\"\nhttps://gw.example/v1\"\"\"\nmodel = 1\n";
        let (s, error) = refusal(several);
        assert!((s.other_kept, s.other_argus) == (false, false), "{s:?}");
        assert!(!error.contains("puts the line back"), "{error}");
        assert!(error.contains("only the backup keeps it"), "{error}");
        c.connect(true).unwrap();
        c.disconnect().unwrap();
        assert_eq!(std::fs::read_to_string(&c.paths.config).unwrap(), "model = 1\n");
        assert_eq!(std::fs::read_to_string(&c.paths.backup).unwrap(), several);

        // Argus's own line for another port: no promise, as there is nothing of the user's to give back.
        let old_port = format!("{MARK}\nopenai_base_url = \"http://127.0.0.1:8790/v1\"\n\n{ORIGINAL}");
        let (s, error) = refusal(&old_port);
        assert!((s.other_kept, s.other_argus) == (false, true), "{s:?}");
        assert!(!error.contains("puts the line back"), "{error}");
        assert!(
            error.contains("Argus's line for another port") && error.contains("--force to point it at port 8787"),
            "{error}"
        );
        c.connect(true).unwrap();
        c.disconnect().unwrap();
        assert_eq!(std::fs::read_to_string(&c.paths.config).unwrap(), ORIGINAL);

        // Nothing there, or connected: neither is set, nor in the JSON.
        for text in [ORIGINAL.to_string(), format!("{MARK}\n{LINE}\n\n{ORIGINAL}")] {
            std::fs::write(&c.paths.config, &text).unwrap();
            let s = c.status().unwrap();
            assert!(!s.other_kept && !s.other_argus, "{s:?}");
            let json = serde_json::to_value(&s).unwrap();
            assert!(json.get("other_kept").is_none() && json.get("other_argus").is_none());
        }
    }

    #[test]
    fn disconnect_says_what_changed_when_the_line_had_no_effect() {
        let home = tempfile::tempdir().unwrap();
        let host = host();
        let c = codex(&host, home.path());
        let provider = "model_provider = \"acme-gateway\"\n[model_providers.acme-gateway]\nbase_url = \
                        \"https://gateway.example.com/v1\"\n";
        for (original, said) in [
            (
                provider.to_string(),
                "Argus's line, which had no effect, is out of Codex's config.toml",
            ),
            (
                format!("openai_base_url = \"https://gw.example/v1\"\n{provider}"),
                "Argus's line, which had no effect, is out of Codex's config.toml, and the line with \
                 https://gw.example/v1 is back in its place",
            ),
        ] {
            std::fs::write(&c.paths.config, &original).unwrap();
            c.connect(true).unwrap();
            let s = c.disconnect().unwrap();
            assert_eq!(std::fs::read_to_string(&c.paths.config).unwrap(), original);
            let message = s.message.clone().unwrap();
            assert!(message.starts_with(said), "{message}");
            let shown = render(&s);
            // Nothing in the words says the requests went or go through Argus or to OpenAI now.
            assert!(
                !shown.contains("OpenAI directly again") && !shown.contains(" again, as before Argus"),
                "{shown}"
            );
            assert!(shown.contains("Codex uses the provider 'acme-gateway'"), "{shown}");
        }

        // A provider whose own address is Argus: the line had no effect there either.
        let own = "model_provider = \"local\"\n[model_providers.local]\nbase_url = \"http://127.0.0.1:8787/v1\"\n";
        std::fs::write(&c.paths.config, format!("{MARK}\n{LINE}\n\n{own}")).unwrap();
        let s = c.disconnect().unwrap();
        assert!(s.effective, "{s:?}");
        assert!(s.message.unwrap().contains("which had no effect"));
        assert!(render(&c.status().unwrap()).contains("through Argus (its provider 'local')"));
    }

    /// The install script's `remove_codex_line` (its fallback when `argus codex disconnect`
    /// fails or is too old), run on `config` as the script runs it; `false` without python3.
    fn install_script_fallback(config: &Path) -> bool {
        let python = Path::new("/usr/bin/python3");
        if !python.is_file() {
            eprintln!("no /usr/bin/python3: the install script's fallback is not tried");
            return false;
        }
        let script = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/install-macos.sh");
        let script = std::fs::read_to_string(script).unwrap();
        // The script hands the fallback the same comments as Argus writes.
        let value = |name: &str| {
            let line = script.lines().find(|l| l.starts_with(&format!("{name}=\""))).unwrap();
            line[name.len() + 2..line.len() - 1].to_string()
        };
        assert_eq!(
            [value("MARK"), value("OLD_MARK"), value("REPLACED")],
            [MARK, LEGACY_MARK, REPLACED]
        );
        let start = script.find("<<'PY'\n").unwrap() + "<<'PY'\n".len();
        let end = start + script[start..].find("\nPY\n").unwrap() + 1;
        let out = std::process::Command::new(python)
            .arg("-c")
            .arg(&script[start..end])
            .arg(config)
            .args([MARK, LEGACY_MARK, REPLACED])
            .output()
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        true
    }

    #[test]
    fn the_install_scripts_fallback_also_puts_a_replaced_line_back() {
        let gateway = "openai_base_url = \"https://gateway.example.com/v1\"";
        for (original, force) in [
            (ORIGINAL.to_string(), false),
            (String::new(), false),
            (format!("{gateway}\n{ORIGINAL}"), true),
            (
                "model = 1\r\n# from IT\r\nopenai_base_url = 'https://gw.example/v1' # gateway\r\n[a]\r\nb = 2\r\n"
                    .to_string(),
                true,
            ),
            (
                "model = 1\nopenai_base_url = \"https://gw.example/v1\"".to_string(),
                true,
            ),
            (
                "\u{feff}openai_base_url = \"https://gw.example/v1\"\nmodel = 1\n".to_string(),
                true,
            ),
            (
                "  openai_base_url   =   \"https://gw.example/v1\"\t# spaced\n\nmodel = 1\n".to_string(),
                true,
            ),
        ] {
            let home = tempfile::tempdir().unwrap();
            let host = host();
            let c = codex(&host, home.path());
            std::fs::write(&c.paths.config, &original).unwrap();
            c.connect(force).unwrap();
            assert_ne!(std::fs::read_to_string(&c.paths.config).unwrap(), original);
            if !install_script_fallback(&c.paths.config) {
                return;
            }
            assert_eq!(
                std::fs::read_to_string(&c.paths.config).unwrap(),
                original,
                "{original:?}"
            );
        }

        // A kept comment that is not an openai_base_url line goes with Argus's lines, as in
        // `disconnect`.
        let home = tempfile::tempdir().unwrap();
        let config = home.path().join("config.toml");
        std::fs::write(&config, format!("{MARK}\n{REPLACED}model = 1\n{LINE}\n\n{ORIGINAL}")).unwrap();
        if install_script_fallback(&config) {
            assert_eq!(std::fs::read_to_string(&config).unwrap(), format!("\n{ORIGINAL}"));
        }
    }

    #[test]
    fn a_kept_line_that_does_not_parse_is_removed_as_before() {
        let home = tempfile::tempdir().unwrap();
        let host = host();
        let c = codex(&host, home.path());
        for kept in ["model = 1", "openai_base_url = ", "not toml at all"] {
            let text = format!("{MARK}\n{REPLACED}{kept}\n{LINE}\n\n{ORIGINAL}");
            std::fs::write(&c.paths.config, &text).unwrap();
            let s = c.status().unwrap();
            assert!(s.connected && s.replaced.is_none(), "{kept}");
            let s = c.disconnect().unwrap();
            assert!(s.message.unwrap().contains("OpenAI directly again"), "{kept}");
            assert_eq!(
                std::fs::read_to_string(&c.paths.config).unwrap(),
                format!("\n{ORIGINAL}"),
                "{kept}"
            );
        }
    }

    #[test]
    fn another_provider_is_reported_and_connecting_is_refused() {
        let home = tempfile::tempdir().unwrap();
        let host = host();
        let c = codex(&host, home.path());
        let config = c.paths.config.display().to_string();
        let text = "model_provider = \"acme-gateway\"\n\n[model_providers.acme-gateway]\nname = \"Acme\"\nbase_url = \
                    \"https://gateway.example.com/v1\"\n";
        std::fs::write(&c.paths.config, text).unwrap();
        let s = c.status().unwrap();
        assert!(!s.connected && !s.effective);
        let provider = s.provider.clone().unwrap();
        assert_eq!(
            (provider.value.as_str(), provider.source.as_str(), provider.company),
            ("acme-gateway", config.as_str(), false)
        );
        assert_eq!(
            s.blocked.as_deref(),
            Some(
                format!(
                    "Codex uses the provider 'acme-gateway' (model_provider in {config}), so its requests do not go \
                     through Argus."
                )
                .as_str()
            )
        );
        assert!(
            render(&s).contains("Codex uses the provider 'acme-gateway'"),
            "{}",
            render(&s)
        );

        // Refused: nothing written, nothing registered, the state goes with the error.
        let f = c.connect(false).unwrap_err();
        assert!(
            f.error.contains("Codex uses the provider 'acme-gateway'") && f.error.contains("--force"),
            "{}",
            f.error
        );
        let json = f.to_json();
        assert_eq!(
            (json["effective"].clone(), json["provider"]["value"].clone()),
            (false.into(), "acme-gateway".into())
        );
        assert_eq!(std::fs::read_to_string(&c.paths.config).unwrap(), text);
        assert!(host.calls().is_empty() && !c.paths.backup.exists());

        // --force writes the line and says it does nothing.
        let s = c.connect(true).unwrap();
        assert!(s.connected && !s.effective);
        let message = s.message.unwrap();
        assert!(
            message.contains("but it has no effect: Codex uses the provider 'acme-gateway'"),
            "{message}"
        );
        assert!(render(&c.status().unwrap()).contains("Argus's line in config.toml has no effect"));
        c.disconnect().unwrap();
        assert_eq!(std::fs::read_to_string(&c.paths.config).unwrap(), text);

        // The provider of the profile `profile` selects; another profile changes nothing.
        let profile = format!("{MARK}\n{LINE}\n\nprofile = \"work\"\n[profiles.work]\nmodel_provider = \"acme\"\n");
        std::fs::write(&c.paths.config, &profile).unwrap();
        let s = c.status().unwrap();
        assert!(s.connected && !s.effective);
        assert_eq!(s.provider.unwrap().profile.as_deref(), Some("work"));
        assert!(s.blocked.unwrap().contains("'acme' of the profile 'work' ("));
        std::fs::write(&c.paths.config, profile.replace("\"work\"\n", "\"home\"\n")).unwrap();
        let s = c.status().unwrap();
        assert!(s.effective && s.blocked.is_none() && s.provider.is_none());

        // A provider whose own address is Argus does go through it.
        let own = "model_provider = \"local\"\n[model_providers.local]\nbase_url = \"http://localhost:8787/v1/\"\n";
        std::fs::write(&c.paths.config, own).unwrap();
        let s = c.status().unwrap();
        assert!(!s.connected && s.effective && s.blocked.is_none());
        assert!(
            render(&s).contains("through Argus (its provider 'local')"),
            "{}",
            render(&s)
        );
        // `openai` by name is the built-in one.
        std::fs::write(
            &c.paths.config,
            format!("{MARK}\n{LINE}\n\nmodel_provider = \"openai\"\n"),
        )
        .unwrap();
        let s = c.status().unwrap();
        assert!(s.effective && s.provider.is_none());
    }

    #[test]
    fn the_daemon_hears_where_codex_sends_its_requests_and_when_it_compacts() {
        let home = tempfile::tempdir().unwrap();
        let host = host();
        let c = codex(&host, home.path());
        std::fs::create_dir_all(c.company.requirements.parent().unwrap()).unwrap();
        let setup = |text: &str| {
            std::fs::write(&c.paths.config, text).unwrap();
            c.setup()
        };
        assert_eq!(c.setup(), CodexSetup::default(), "no file: nothing is set");
        assert_eq!(setup(ORIGINAL), CodexSetup::default());
        assert_eq!(setup("model = \n[x"), CodexSetup::default(), "not TOML");
        assert_eq!(setup(&format!("{MARK}\n{LINE}\n")).route, CodexRoute::Through);
        let other_port = LINE.replace("8787", "9999");
        assert_eq!(setup(&format!("{MARK}\n{other_port}\n")).route, CodexRoute::Open);

        let elsewhere = |text: &str| match setup(text).route {
            CodexRoute::Elsewhere(why) => why,
            route => panic!("{text}: {route:?}"),
        };
        let own = elsewhere("openai_base_url = \"https://gateway.example.com/v1\"\n");
        assert!(
            own.starts_with("Codex's model address is https://gateway.example.com/v1 ("),
            "{own}"
        );
        assert!(elsewhere("model_provider = \"acme\"\n").starts_with("Codex uses the provider 'acme' "));

        let limit = "model_auto_compact_token_limit = 120000\n";
        let config = c.paths.config.display().to_string();
        assert_eq!(setup(limit).compact_limit, Some((120_000, config)));
        std::fs::write(&c.company.managed, limit.replace("120000", "90000")).unwrap();
        let managed = c.company.managed.display().to_string();
        assert_eq!(
            setup(limit).compact_limit,
            Some((90_000, managed)),
            "the company's wins"
        );
    }

    #[test]
    fn the_daemon_hears_whether_a_model_answers_codex_s_questions() {
        let home = tempfile::tempdir().unwrap();
        let host = host();
        let c = codex(&host, home.path());
        std::fs::create_dir_all(c.company.requirements.parent().unwrap()).unwrap();
        let of = |own: &str, managed: &str, requirements: &str| {
            std::fs::write(&c.paths.config, own).unwrap();
            std::fs::write(&c.company.managed, managed).unwrap();
            std::fs::write(&c.company.requirements, requirements).unwrap();
            c.setup().model_reviews
        };
        let [person, model, older] =
            ["user", "auto_review", "guardian_subagent"].map(|who| format!("approvals_reviewer = \"{who}\"\n"));
        assert!(!of("", "", "") && !of(&person, "", ""));
        assert!(of(&model, "", "") && of(&older, "", ""));
        // The company's file wins.
        assert!(!of(&model, &person, "") && of(&person, &model, ""));
        // So does the profile that is chosen.
        let profile = |name: &str| format!("profile = \"{name}\"\n{person}[profiles.work]\n{model}");
        assert!(of(&profile("work"), "", "") && !of(&profile("home"), "", ""));
        // Where the company allows only one of them, it is that one.
        let allows = |who: &str| format!("allowed_approvals_reviewers = [{who}]\n");
        let [one, other, both] = ["\"user\"", "\"auto_review\"", "\"user\", \"auto_review\""].map(allows);
        assert!(!of("", "", &one) && !of(&model, "", &one));
        assert!(of("", "", &other) && of(&person, "", &other));
        assert!(!of("", "", &both) && of(&model, "", &both));
    }

    #[test]
    fn company_files_win_over_the_users_file() {
        let home = tempfile::tempdir().unwrap();
        let host = host();
        let c = codex(&host, home.path());
        std::fs::create_dir_all(c.company.requirements.parent().unwrap()).unwrap();
        let connected = format!("{MARK}\n{LINE}\n\n{ORIGINAL}");
        std::fs::write(&c.paths.config, &connected).unwrap();
        let requirements = c.company.requirements.display().to_string();

        // Required by the company: wins over the user's own choice, a profile's too.
        std::fs::write(&c.company.requirements, "model_provider = \"acme-gateway\"\n").unwrap();
        let own_choice = format!(
            "{MARK}\n{LINE}\n\nmodel_provider = \"openai\"\nprofile = \"p\"\n{ORIGINAL}[profiles.p]\nmodel_provider = \
             \"openai\"\n"
        );
        std::fs::write(&c.paths.config, &own_choice).unwrap();
        assert!(!c.status().unwrap().effective);
        std::fs::write(&c.paths.config, &connected).unwrap();
        let s = c.status().unwrap();
        assert!(s.connected && !s.effective);
        assert_eq!(
            s.blocked.as_deref(),
            Some(
                format!(
                    "Codex uses the provider 'acme-gateway' set by your company ({requirements}), so its requests do \
                     not go through Argus."
                )
                .as_str()
            )
        );
        assert!(s.provider.unwrap().company);
        assert!(c.connect(false).is_err());
        assert_eq!(std::fs::read_to_string(&c.paths.config).unwrap(), connected);
        std::fs::remove_file(&c.company.requirements).unwrap();

        // The company's managed config sets the address: it wins over the line.
        std::fs::write(
            &c.company.managed,
            "openai_base_url = \"https://gateway.example.com/v1\"\n",
        )
        .unwrap();
        let s = c.status().unwrap();
        assert!(s.connected && !s.effective);
        let url = s.company_url.unwrap();
        assert_eq!(url.value, "https://gateway.example.com/v1");
        assert!(s
            .blocked
            .unwrap()
            .starts_with("Your company sets Codex's model address to https://gateway.example.com/v1 ("));
        // A file that is not TOML is skipped.
        std::fs::write(&c.company.managed, "openai_base_url = \n[x").unwrap();
        assert!(c.status().unwrap().effective);
        std::fs::remove_file(&c.company.managed).unwrap();

        // The machine's config.toml: the user's file wins over it.
        std::fs::write(
            &c.company.system,
            "openai_base_url = \"https://gateway.example.com/v1\"\nmodel_provider = \"acme\"\n",
        )
        .unwrap();
        let s = c.status().unwrap();
        assert!(s.blocked.unwrap().contains("'acme' set for every user of this Mac ("));
        std::fs::write(&c.paths.config, format!("model_provider = \"openai\"\n{connected}")).unwrap();
        let s = c.status().unwrap();
        assert!(s.effective && s.blocked.is_none(), "{s:?}");
        std::fs::write(&c.paths.config, "").unwrap();
        let s = c.status().unwrap();
        assert!(s.blocked.is_some() && !s.effective);
    }

    #[test]
    fn the_companys_list_of_providers_leaves_out_the_addresses_of_other_files() {
        let home = tempfile::tempdir().unwrap();
        let host = host();
        let c = codex(&host, home.path());
        std::fs::create_dir_all(c.company.requirements.parent().unwrap()).unwrap();
        let set = |requirements: &str, config: &str| {
            std::fs::write(&c.company.requirements, requirements).unwrap();
            std::fs::write(&c.paths.config, config).unwrap();
            c.status().unwrap()
        };
        let why = format!(
            "Your company decides which model providers Codex uses ({}), so its requests do not go through Argus.",
            c.company.requirements.display()
        );
        let connected = format!("{MARK}\n{LINE}\n\n{ORIGINAL}");
        let provider = |id: &str, port| format!("[model_providers.{id}]\nbase_url = \"http://127.0.0.1:{port}/v1\"\n");
        let own = format!("model_provider = \"local\"\n{}", provider("local", 8787));
        for requirements in [
            "allowed_model_providers = [\"openai\"]\n",
            "allowed_model_providers = [\"local\", \"openai\"]\n",
            "allowed_model_providers = []\n",
            "[gateway]\nbase_url = \"https://gateway.example.com\"\n",
            "allowed_model_providers = [\"openai\"]\n[gateway]\nbase_url = \"https://gateway.example.com\"\n",
            &format!("allowed_model_providers = [\"acme\"]\n{}", provider("acme", 9999)),
        ] {
            for config in [&connected, &own] {
                let s = set(requirements, config);
                assert_eq!(
                    (s.effective, s.blocked),
                    (false, Some(why.clone())),
                    "{requirements}{config}"
                );
                assert_eq!(c.setup().route, CodexRoute::Elsewhere(why.clone()));
                let refused = c.connect(false).unwrap_err().error;
                assert!(refused.starts_with(&why) && refused.contains("--force"), "{refused}");
                assert_eq!(&std::fs::read_to_string(&c.paths.config).unwrap(), config);
            }
        }
        // The company's own file may send them here, for the first provider or the one it chooses.
        let here = provider("acme", 8787);
        for requirements in [
            format!("allowed_model_providers = [\"acme\", \"openai\"]\n{here}"),
            format!("model_provider = \"acme\"\nallowed_model_providers = [\"openai\", \"acme\"]\n{here}"),
        ] {
            let s = set(&requirements, ORIGINAL);
            assert_eq!((s.effective, s.blocked), (true, None), "{requirements}");
            assert!(s.provider.is_some_and(|p| p.value == "acme" && p.company));
        }
        // In a file that is not the company's they mean nothing.
        let ours = format!("allowed_model_providers = [\"acme\"]\n{connected}[gateway]\n");
        assert!(set("", &ours).effective);
    }

    #[test]
    fn managed_preferences_are_read_with_plutil() {
        let home = tempfile::tempdir().unwrap();
        let host = host();
        let c = codex(&host, home.path());
        let [own, machine] = [&c.company.preferences[0], &c.company.preferences[1]];
        assert!(own.ends_with("Library/Managed Preferences/dev/com.openai.codex.plist"));
        assert!(machine.ends_with("Library/Managed Preferences/com.openai.codex.plist"));
        std::fs::write(&c.paths.config, format!("{MARK}\n{LINE}\n\n")).unwrap();
        // No such files: plutil is not run.
        assert!(c.status().unwrap().effective);
        assert!(host.calls().is_empty());

        let extract = |key: &str, plist: &Path| format!("plutil -extract {key} raw -o - {}", plist.display());
        let toml_in = |text: &str| {
            let alphabet = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
            let mut out = String::new();
            for chunk in text.as_bytes().chunks(3) {
                let n = chunk
                    .iter()
                    .enumerate()
                    .fold(0u32, |n, (i, b)| n | u32::from(*b) << (16 - 8 * i));
                for i in 0..4 {
                    out.push(if i <= chunk.len() {
                        alphabet[(n >> (18 - 6 * i) & 63) as usize] as char
                    } else {
                        '='
                    });
                }
            }
            Output::new(0, &format!("{out}\n"), "")
        };
        let none = || Output::new(1, "", "No value at that key path or invalid key path");
        for plist in [own, machine] {
            std::fs::create_dir_all(plist.parent().unwrap()).unwrap();
            std::fs::write(plist, "bplist00").unwrap();
        }
        host.answer(&extract("config_toml_base64", own), vec![none()]);
        host.answer(
            &extract("requirements_toml_base64", own),
            vec![toml_in(
                "model_provider = \"acme-gateway\"\n[mcp_servers.docs]\nidentity = { command = \"docs\" }\n",
            )],
        );
        host.answer(
            &extract("config_toml_base64", machine),
            vec![toml_in("model_provider = \"other\"\n")],
        );
        host.answer(
            &extract("requirements_toml_base64", machine),
            vec![toml_in("model_provider = \"other\"\n")],
        );
        let s = c.status().unwrap();
        // The user's own preference wins over the machine's.
        let provider = s.provider.unwrap();
        assert_eq!(provider.value, "acme-gateway");
        assert_eq!(provider.source, format!("{} (requirements_toml_base64)", own.display()));
        assert!(s.blocked.unwrap().contains("set by your company ("));
        assert!(s.mcp_blocked.unwrap().contains("local_graph is not one of them"));
        assert_eq!(
            host.calls_to("plutil"),
            [
                extract("config_toml_base64", own),
                extract("config_toml_base64", machine),
                extract("requirements_toml_base64", own),
                // Whether the hook of `wrap on` may run: every requirement counts.
                extract("requirements_toml_base64", own),
                extract("requirements_toml_base64", machine),
            ]
        );
    }

    #[test]
    fn the_companys_list_of_mcp_servers_is_reported() {
        let home = tempfile::tempdir().unwrap();
        let host = host();
        let c = codex(&host, home.path());
        std::fs::create_dir_all(c.company.requirements.parent().unwrap()).unwrap();
        for (list, blocked) in [
            ("[mcp_servers]\n", Some("turns off every MCP server")),
            (
                "[mcp_servers.docs.identity]\ncommand = \"docs\"\n",
                Some("local_graph is not one of them"),
            ),
            (
                "[mcp_servers.local_graph.identity]\nurl = \"http://127.0.0.1:8787/mcp\"\n",
                None,
            ),
            // The same address, spelled another way.
            (
                "[mcp_servers.local_graph.identity]\nurl = \"http://localhost:8787/mcp/\"\n",
                None,
            ),
            // Approved by name, but only as another server.
            (
                "[mcp_servers.local_graph.identity]\nurl = \"http://127.0.0.1:9999/mcp\"\n",
                Some("allows the MCP server local_graph only at http://127.0.0.1:9999/mcp ("),
            ),
            (
                "[mcp_servers.local_graph]\nidentity = { command = \"graph-tools\" }\n",
                Some("only as the command 'graph-tools' ("),
            ),
            ("[mcp_servers.local_graph]\n", None),
            ("allowed_sandbox_modes = [\"read-only\"]\n", None),
        ] {
            std::fs::write(&c.company.requirements, list).unwrap();
            std::fs::write(&c.paths.config, "").unwrap();
            let s = c.connect(false).unwrap();
            assert!(s.effective, "{list}");
            let message = s.message.clone().unwrap();
            match blocked {
                Some(words) => {
                    assert!(s.mcp_blocked.as_deref().unwrap_or_default().contains(words), "{list}");
                    assert!(message.contains(words), "{message}");
                    assert!(render(&s).contains(words));
                }
                None => assert!(s.mcp_blocked.is_none(), "{list}"),
            }
        }

        // What the user's config registers counts, not the address connect would register.
        let by_command = "[mcp_servers.local_graph]\ncommand = \"/Users/dev/.local/bin/argus\"\nargs = [\"mcp\"]\n";
        let by_url = "[mcp_servers.local_graph]\nurl = \"http://127.0.0.1:8790/mcp\"\n";
        for (registered, identity, blocked) in [
            (
                by_command,
                "url = \"http://127.0.0.1:8787/mcp\"",
                Some("but Argus's graph tools are registered as a command,"),
            ),
            // Two commands are not compared.
            (by_command, "command = \"argus\"", None),
            (
                by_url,
                "url = \"http://127.0.0.1:8787/mcp\"",
                Some("but Argus's graph tools are at http://127.0.0.1:8790/mcp,"),
            ),
            (by_url, "url = \"http://127.0.0.1:8790/mcp\"", None),
        ] {
            let list = format!("[mcp_servers.local_graph.identity]\n{identity}\n");
            std::fs::write(&c.company.requirements, &list).unwrap();
            std::fs::write(&c.paths.config, registered).unwrap();
            let s = c.status().unwrap();
            match blocked {
                Some(words) => assert!(s.mcp_blocked.unwrap_or_default().contains(words), "{list}{registered}"),
                None => assert!(s.mcp_blocked.is_none(), "{list}{registered}"),
            }
        }
    }

    #[test]
    fn base64_reads_what_plutil_prints() {
        assert_eq!(
            base64("bW9kZWxfcHJvdmlkZXIgPSAiYWNtZSIK\n").unwrap(),
            b"model_provider = \"acme\"\n"
        );
        assert_eq!(base64("YQ==").unwrap(), b"a");
        assert_eq!(base64("YWI=").unwrap(), b"ab");
        assert_eq!(base64("").unwrap(), b"");
        assert_eq!(base64("Y W\nJj").unwrap(), b"abc");
        assert!(base64("not base64!").is_none());
    }
}
