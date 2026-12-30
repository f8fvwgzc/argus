//! The product's names in one place: the binary, the data and per-repository
//! folders, the config file, the HTTP prefix and the environment variables,
//! each next to the name it had before the rename (lge). The old names keep
//! working: they are read as a fallback and never written for new state.

use std::path::{Path, PathBuf};

/// The product, as people read it.
pub const PRODUCT: &str = "Argus";
/// The command-line binary.
pub const BIN: &str = "argus";
/// The binary's old name, kept as a symlink by the installer.
pub const LEGACY_BIN: &str = "lge";
/// The data folder under the home folder, and the per-repository folder.
pub const HOME_DIR: &str = ".argus";
/// The old data and per-repository folder.
pub const LEGACY_HOME_DIR: &str = ".lge";
/// The per-repository config file.
pub const CONFIG_FILE: &str = "argus.toml";
/// The old per-repository config file, read when the new one is missing.
pub const LEGACY_CONFIG_FILE: &str = "lge.toml";
/// The daemon's HTTP API prefix.
pub const API_PREFIX: &str = "/argus/api/";
/// The old HTTP API prefix, still answered.
pub const LEGACY_API_PREFIX: &str = "/lge/api/";
/// The bundle identifier of the desktop app.
pub const APP_BUNDLE_ID: &str = "io.github.f8fvwgzc.argus";
/// The launchd label of the daemon's LaunchAgent.
pub const LAUNCHD_LABEL: &str = "io.github.f8fvwgzc.argus.daemon";
/// The old launchd label, booted out and removed by the installer.
pub const LEGACY_LAUNCHD_LABEL: &str = "dev.lge.daemon";
/// The release until which, at least, the old names keep working.
pub const LEGACY_UNTIL: &str = "1.0.0";

/// Environment variables as (new, old) pairs. The old name is read when the
/// new one is unset; see [`legacy_env`].
pub const ENV: &[(&str, &str)] = &[
    ("ARGUS_HOST", "LGE_HOST"),
    ("ARGUS_PORT", "LGE_PORT"),
    ("ARGUS_HOME", "LGE_HOME"),
    ("ARGUS_WORKSPACE", "LGE_WORKSPACE"),
    ("ARGUS_CODEX_HOME", "LGE_CODEX_HOME"),
    ("ARGUS_UPSTREAM_API", "LGE_UPSTREAM_API"),
    ("ARGUS_UPSTREAM_CHATGPT", "LGE_UPSTREAM_CHATGPT"),
    ("ARGUS_DAEMON", "LGE_DAEMON"),
];

/// The (new, old, value) of each old variable that is set while its new name
/// is not, read through `get`. The caller sets the new name to the value.
pub fn legacy_env(get: impl Fn(&str) -> Option<String>) -> Vec<(&'static str, &'static str, String)> {
    ENV.iter()
        .filter(|(new, _)| get(new).is_none())
        .filter_map(|(new, old)| get(old).map(|v| (*new, *old, v)))
        .collect()
}

/// The per-repository config file: `argus.toml` when it exists, else
/// `lge.toml` when that exists, else `argus.toml` (which does not exist).
pub fn config_path(root: &Path) -> PathBuf {
    let new = root.join(CONFIG_FILE);
    if new.is_file() {
        return new;
    }
    let old = root.join(LEGACY_CONFIG_FILE);
    if old.is_file() {
        return old;
    }
    new
}

/// Whether `dir` holds a daemon's data: its settings (`daemon.json`), its
/// usage log (`usage.lbug`) or its graphs (`graphs/`).
pub fn holds_data(dir: &Path) -> bool {
    dir.join("daemon.json").is_file() || dir.join("usage.lbug").exists() || dir.join("graphs").is_dir()
}

/// The data folder as it is before any move: `~/.argus`, except while `~/.lge`
/// is still a folder of its own (not the link a migration leaves) and
/// `~/.argus` holds no daemon data (it is missing, or holds only files such as
/// a log or the desktop app's settings); then `~/.lge`. Never moves anything:
/// only `argus serve` and `argus migrate` do.
pub fn data_dir(home: &Path) -> PathBuf {
    let new = home.join(HOME_DIR);
    let old = home.join(LEGACY_HOME_DIR);
    let old_is_folder = std::fs::symlink_metadata(&old).is_ok_and(|m| m.is_dir());
    if old_is_folder && !holds_data(&new) {
        return old;
    }
    new
}

/// The folder a repository's own graph and pages live in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoDir {
    pub path: PathBuf,
    /// The old `.lge` folder is used because no `.argus` folder exists.
    pub legacy: bool,
}

/// `<repo>/.argus` when it exists, else `<repo>/.lge` when that exists, else
/// `<repo>/.argus`. A repository's folder is never moved: its pages may be
/// committed, and an MCP server may have it open.
pub fn repo_dir(repo: &Path) -> RepoDir {
    let new = repo.join(HOME_DIR);
    let old = repo.join(LEGACY_HOME_DIR);
    if !new.exists() && old.is_dir() {
        return RepoDir {
            path: old,
            legacy: true,
        };
    }
    RepoDir {
        path: new,
        legacy: false,
    }
}

/// Whether a folder name is one of the product's own folders (`.argus` or `.lge`).
pub fn is_own_dir(name: &str) -> bool {
    name == HOME_DIR || name == LEGACY_HOME_DIR
}

/// The part of a request path after the API prefix, under either name:
/// `/argus/api/status` and `/lge/api/status` both give `status`.
pub fn api_path(path: &str) -> Option<&str> {
    path.strip_prefix(API_PREFIX)
        .or_else(|| path.strip_prefix(LEGACY_API_PREFIX))
}

/// Whether the program was started under the old binary name (`lge`).
pub fn is_legacy_invocation(argv0: &str) -> bool {
    Path::new(argv0)
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n == LEGACY_BIN)
}

/// The one-line notice printed on stderr when started as `lge`.
pub fn legacy_bin_notice() -> String {
    format!("{LEGACY_BIN} is now {BIN}; the {LEGACY_BIN} name keeps working until at least {LEGACY_UNTIL}")
}

/// The name carried by the text Argus adds to what the model sees: the notes in
/// shortened tool outputs (`argus: 40 lines left out ...`) and the tag of a
/// context pack (`<argus_context>`).
///
/// The provider caches a prompt's start only while it stays byte-identical, and
/// a restarted daemon rebuilds every rewritten item. So a conversation keeps the
/// name it started with: its ledger records [`Marker::version`], an older ledger
/// (without one) reads as [`Marker::Legacy`], and its items replay with `lge:`
/// and `<lge_context>` byte for byte. Parsers accept both names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Marker {
    /// `lge:` and `<lge_context>`: conversations started before the rename.
    Legacy,
    /// `argus:` and `<argus_context>`.
    #[default]
    Current,
}

impl Marker {
    /// The marker of a ledger's version number: 0 (an older ledger) is [`Marker::Legacy`].
    pub const fn from_version(version: u8) -> Marker {
        if version == 0 {
            Marker::Legacy
        } else {
            Marker::Current
        }
    }

    /// The version number a ledger keeps.
    pub const fn version(self) -> u8 {
        match self {
            Marker::Legacy => 0,
            Marker::Current => 1,
        }
    }

    /// How a note line starts: `argus:` or `lge:`.
    pub const fn note(self) -> &'static str {
        match self {
            Marker::Legacy => "lge:",
            Marker::Current => "argus:",
        }
    }

    /// The tag around a context pack: `argus_context` or `lge_context`.
    pub const fn context_tag(self) -> &'static str {
        match self {
            Marker::Legacy => "lge_context",
            Marker::Current => "argus_context",
        }
    }
}

/// Every note prefix ever written, the current one first.
pub const NOTE_PREFIXES: [&str; 2] = [Marker::Current.note(), Marker::Legacy.note()];

/// Every context-pack opening tag ever written, the current one first.
pub const CONTEXT_OPEN_TAGS: [&str; 2] = ["<argus_context>", "<lge_context>"];

/// The note prefix `line` starts with, under either name.
pub fn note_prefix_of(line: &str) -> Option<&'static str> {
    NOTE_PREFIXES.into_iter().find(|p| line.starts_with(p))
}

thread_local! {
    static MARKER: std::cell::Cell<Marker> = const { std::cell::Cell::new(Marker::Current) };
}

/// The marker of the conversation being decided on this thread (see
/// [`with_marker`]); [`Marker::Current`] outside of one.
pub fn marker() -> Marker {
    MARKER.with(|m| m.get())
}

/// How a note line starts in the conversation being decided: `argus:`, or
/// `lge:` in a conversation started before the rename.
pub fn note() -> &'static str {
    marker().note()
}

/// Run `f` with `marker` as the thread's marker, and put the previous one back
/// afterwards (after a panic too). The session wraps every decision in it, so
/// the rules that write notes need no parameter for it.
pub fn with_marker<R>(marker: Marker, f: impl FnOnce() -> R) -> R {
    struct Restore(Marker);
    impl Drop for Restore {
        fn drop(&mut self) {
            MARKER.with(|m| m.set(self.0));
        }
    }
    let _restore = Restore(MARKER.with(|m| m.replace(marker)));
    f()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("argus-names-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_config_file_prefers_the_new_name_and_falls_back_to_the_old() {
        let root = temp("config");
        assert_eq!(config_path(&root), root.join("argus.toml"));
        std::fs::write(root.join("lge.toml"), "").unwrap();
        assert_eq!(config_path(&root), root.join("lge.toml"));
        std::fs::write(root.join("argus.toml"), "").unwrap();
        assert_eq!(config_path(&root), root.join("argus.toml"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn folders_resolve_to_the_new_name_unless_only_the_old_exists() {
        let home = temp("dirs");
        assert_eq!(data_dir(&home), home.join(".argus"));
        assert_eq!(
            repo_dir(&home),
            RepoDir {
                path: home.join(".argus"),
                legacy: false
            }
        );
        std::fs::create_dir(home.join(".lge")).unwrap();
        assert_eq!(data_dir(&home), home.join(".lge"));
        assert!(repo_dir(&home).legacy);
        // A `.argus` without daemon data (a log, the app's settings) does not hide the old data.
        std::fs::create_dir(home.join(".argus")).unwrap();
        std::fs::write(home.join(".argus/serve.log"), "").unwrap();
        assert_eq!(data_dir(&home), home.join(".lge"));
        assert!(!repo_dir(&home).legacy);
        std::fs::write(home.join(".argus/daemon.json"), "{}").unwrap();
        assert_eq!(data_dir(&home), home.join(".argus"));
        // After a migration `~/.lge` is a link to `.argus`.
        std::fs::remove_dir(home.join(".lge")).unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(".argus", home.join(".lge")).unwrap();
        assert_eq!(data_dir(&home), home.join(".argus"));
        std::fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn both_api_prefixes_reach_the_same_endpoint() {
        assert_eq!(api_path("/argus/api/status"), Some("status"));
        assert_eq!(api_path("/lge/api/sessions/x/requests"), Some("sessions/x/requests"));
        assert_eq!(api_path("/v1/responses"), None);
        assert_eq!(api_path("/argus/apix"), None);
    }

    #[test]
    fn old_variables_fill_in_only_where_the_new_ones_are_unset() {
        let env = [("LGE_PORT", "9911"), ("LGE_HOME", "/old"), ("ARGUS_HOME", "/new")];
        let get = |k: &str| env.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
        assert_eq!(legacy_env(get), vec![("ARGUS_PORT", "LGE_PORT", "9911".to_string())]);
    }

    #[test]
    fn the_marker_is_scoped_and_an_older_ledger_keeps_the_old_name() {
        assert_eq!(note(), "argus:");
        let inner = with_marker(Marker::from_version(0), || {
            assert_eq!(with_marker(Marker::Current, note), "argus:");
            (note(), marker().context_tag())
        });
        assert_eq!(inner, ("lge:", "lge_context"));
        assert_eq!(note(), "argus:", "restored");
        assert_eq!(Marker::from_version(Marker::default().version()), Marker::Current);
        assert_eq!(note_prefix_of("lge: 3 lines left out"), Some("lge:"));
        assert_eq!(note_prefix_of("argus: 3 lines left out"), Some("argus:"));
        assert_eq!(note_prefix_of("large: no"), None);
        for (m, tag) in [
            (Marker::Current, CONTEXT_OPEN_TAGS[0]),
            (Marker::Legacy, CONTEXT_OPEN_TAGS[1]),
        ] {
            assert_eq!(format!("<{}>", m.context_tag()), tag);
        }
    }

    #[test]
    fn the_old_binary_name_is_recognised_by_its_file_name() {
        assert!(is_legacy_invocation("/Users/me/.local/bin/lge"));
        assert!(is_legacy_invocation("lge"));
        assert!(!is_legacy_invocation("/usr/local/bin/argus"));
        assert!(!is_legacy_invocation("/opt/lge/argus"));
        assert_eq!(
            legacy_bin_notice(),
            "lge is now argus; the lge name keeps working until at least 1.0.0"
        );
    }
}
