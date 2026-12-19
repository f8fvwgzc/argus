//! What Codex's own settings say about folders: the trusted folders of
//! `config.toml`, its worktree root, and the desktop app's saved workspace
//! roots and their labels. Read-only.
//!
//! `.codex-global-state.json` also holds a push token, so only whitelisted
//! keys are kept: every other value is skipped while parsing and never held.

use serde::de::{Deserializer, IgnoredAny, MapAccess, Visitor};
use serde::Deserialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::{Path, PathBuf};

/// The parts of `config.toml` read here; everything else is ignored.
#[derive(Debug, Default, Deserialize)]
struct ConfigFile {
    #[serde(default)]
    projects: BTreeMap<String, IgnoredAnyToml>,
    #[serde(default)]
    desktop: DesktopSection,
}

/// A `[projects."<path>"]` table, whose content is not needed.
#[derive(Debug, Default, Deserialize)]
struct IgnoredAnyToml {}

#[derive(Debug, Default, Deserialize)]
struct DesktopSection {
    #[serde(default, rename = "git-worktree-root")]
    git_worktree_root: Option<String>,
}

/// What Codex's `config.toml` says about folders.
#[derive(Debug, Clone, Default)]
pub(crate) struct CodexConfig {
    /// Folders listed under `[projects."<path>"]`.
    pub folders: Vec<String>,
    /// Where Codex creates its worktrees: `[desktop] git-worktree-root`, else
    /// `<CODEX_HOME>/worktrees` (codex-rs worktree/src/settings.rs).
    pub worktree_root: PathBuf,
}

pub(crate) fn read_config(home: &Path) -> CodexConfig {
    let parsed: ConfigFile = std::fs::read_to_string(home.join("config.toml"))
        .ok()
        .and_then(|t| toml::from_str(&t).ok())
        .unwrap_or_default();
    let worktree_root = parsed
        .desktop
        .git_worktree_root
        .filter(|r| !r.trim().is_empty())
        .map(|r| match r.strip_prefix("~/") {
            Some(rest) => std::env::home_dir().unwrap_or_default().join(rest),
            None => PathBuf::from(r),
        })
        .unwrap_or_else(|| home.join("worktrees"));
    CodexConfig {
        folders: parsed.projects.into_keys().filter(|k| k.starts_with('/')).collect(),
        worktree_root,
    }
}

/// The model provider `config.toml` in the Codex home sets, when Codex reaches
/// it without a sign-in at OpenAI: one with a key of its own, or a local one.
pub fn own_model_provider(home: &Path) -> Option<String> {
    #[derive(Deserialize)]
    struct Profile {
        model_provider: Option<String>,
    }
    #[derive(Deserialize)]
    struct Provider {
        #[serde(default)]
        requires_openai_auth: bool,
    }
    #[derive(Deserialize)]
    struct File {
        model_provider: Option<String>,
        profile: Option<String>,
        #[serde(default)]
        profiles: HashMap<String, Profile>,
        #[serde(default)]
        model_providers: HashMap<String, Provider>,
    }
    let mut file: File = toml::from_str(&std::fs::read_to_string(home.join("config.toml")).ok()?).ok()?;
    let profile = file.profile.and_then(|name| file.profiles.remove(&name));
    let provider = profile.and_then(|p| p.model_provider).or(file.model_provider)?;
    let signs_in = provider == "openai"
        || file
            .model_providers
            .get(&provider)
            .is_some_and(|p| p.requires_openai_auth);
    (!signs_in).then_some(provider)
}

/// Whether `config.toml` in the Codex home has Codex start Argus's graph tools
/// as a program (`command = …`), as older versions of Argus set it up. Codex
/// refuses to start when such an entry is given an address as well.
pub fn starts_graph_tools(home: &Path) -> bool {
    #[derive(Deserialize)]
    struct File {
        #[serde(default)]
        mcp_servers: HashMap<String, toml::Value>,
    }
    let text = std::fs::read_to_string(home.join("config.toml")).unwrap_or_default();
    let file = toml::from_str::<File>(&text).ok();
    file.and_then(|file| file.mcp_servers.get("local_graph")?.get("command").cloned())
        .is_some()
}

/// The desktop app's workspace folders and their labels.
#[derive(Debug, Clone, Default)]
pub(crate) struct Workspaces {
    pub roots: Vec<String>,
    pub labels: HashMap<String, String>,
}

/// Keys of `.codex-global-state.json` that may be read (after an optional
/// `electron-owner-value:` prefix, before a `:<hash>` suffix).
const ALLOWED_KEYS: [&str; 2] = ["electron-saved-workspace-roots", "electron-workspace-root-labels"];

fn allowed(key: &str) -> Option<&'static str> {
    let key = key.strip_prefix("electron-owner-value:").unwrap_or(key);
    ALLOWED_KEYS
        .iter()
        .find(|k| key == **k || key.strip_prefix(**k).is_some_and(|rest| rest.starts_with(':')))
        .copied()
}

/// The whitelisted entries of a JSON object; other values are skipped unread.
struct Whitelisted(Vec<(&'static str, Value)>);

impl<'de> Deserialize<'de> for Whitelisted {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct V;
        impl<'de> Visitor<'de> for V {
            type Value = Whitelisted;
            fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Whitelisted, A::Error> {
                let mut out = Vec::new();
                while let Some(key) = map.next_key::<String>()? {
                    match allowed(&key) {
                        Some(k) => out.push((k, map.next_value::<Value>()?)),
                        None => {
                            map.next_value::<IgnoredAny>()?;
                        }
                    }
                }
                Ok(Whitelisted(out))
            }
        }
        d.deserialize_map(V)
    }
}

pub(crate) fn read_workspaces(home: &Path) -> Workspaces {
    let mut ws = Workspaces::default();
    let Ok(text) = std::fs::read_to_string(home.join(".codex-global-state.json")) else {
        return ws;
    };
    let Ok(Whitelisted(entries)) = serde_json::from_str::<Whitelisted>(&text) else {
        return ws;
    };
    // A value may also be a JSON document kept as a string.
    let unwrap = |v: Value| match v {
        Value::String(s) => serde_json::from_str(&s).unwrap_or(Value::String(s)),
        other => other,
    };
    for (key, value) in entries {
        match (key, unwrap(value)) {
            ("electron-saved-workspace-roots", Value::Array(items)) => {
                ws.roots.extend(
                    items
                        .iter()
                        .filter_map(Value::as_str)
                        .filter(|p| p.starts_with('/'))
                        .map(String::from),
                );
            }
            ("electron-workspace-root-labels", Value::Object(map)) => {
                for (path, label) in map {
                    if let Some(l) = label.as_str().filter(|l| !l.trim().is_empty()) {
                        ws.labels.insert(path, l.trim().to_string());
                    }
                }
            }
            _ => {}
        }
    }
    ws.roots.sort();
    ws.roots.dedup();
    ws
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_folders_and_worktree_root() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join("config.toml"),
            "model = \"x\"\n[projects.\"/a/b\"]\ntrust_level = \"trusted\"\n[desktop]\ngit-worktree-root = \"/wt\"\n[mcp_servers.x.env]\nTOKEN = \"secret\"\n",
        )
        .unwrap();
        let c = read_config(home.path());
        assert_eq!(c.folders, vec!["/a/b"]);
        assert_eq!(c.worktree_root, PathBuf::from("/wt"));
        let none = read_config(Path::new("/nonexistent-argus"));
        assert_eq!(none.worktree_root, PathBuf::from("/nonexistent-argus/worktrees"));
    }

    #[test]
    fn a_model_provider_of_ones_own_needs_no_sign_in_at_openai() {
        let home = tempfile::tempdir().unwrap();
        let own = |config: &str| {
            std::fs::write(home.path().join("config.toml"), config).unwrap();
            own_model_provider(home.path())
        };
        let azure = "[model_providers.azure]\nname = \"Azure\"\nenv_key = \"AZURE_KEY\"\n";
        assert_eq!(
            own(&format!("model_provider = \"azure\"\n{azure}")).as_deref(),
            Some("azure")
        );
        assert_eq!(own("model_provider = \"ollama\"\n").as_deref(), Some("ollama"));
        let profile = "profile = \"work\"\nmodel_provider = \"openai\"\n[profiles.work]\nmodel_provider = \"azure\"\n";
        assert_eq!(own(profile).as_deref(), Some("azure"));
        // OpenAI itself, also through a proxy that takes OpenAI's sign-in.
        for config in [
            "model = \"x\"\n",
            "model_provider = \"openai\"\n",
            "model_provider = \"gate\"\n[model_providers.gate]\nrequires_openai_auth = true\n",
            azure,
            "not toml at all",
        ] {
            assert_eq!(own(config), None, "{config}");
        }
        assert_eq!(own_model_provider(Path::new("/nonexistent-argus")), None);
    }

    #[test]
    fn graph_tools_that_codex_starts_itself_are_seen() {
        let home = tempfile::tempdir().unwrap();
        let starts = |config: &str| {
            std::fs::write(home.path().join("config.toml"), config).unwrap();
            starts_graph_tools(home.path())
        };
        let entry = "[mcp_servers.local_graph]\ncommand = \"/u/.local/bin/argus\"\nargs = [\"mcp\"]\n";
        assert!(starts(entry));
        assert!(starts(&format!(
            "model = \"x\"\n[mcp_servers.docs]\nurl = \"x\"\n{entry}"
        )));
        for config in [
            "",
            "model = \"x\"\n",
            "[mcp_servers.local_graph]\nurl = \"http://127.0.0.1:8787/mcp\"\n",
            "[mcp_servers.docs]\ncommand = \"docs\"\n",
            "mcp_servers = 3\n",
            "not toml at all",
        ] {
            assert!(!starts(config), "{config}");
        }
        assert!(!starts_graph_tools(Path::new("/nonexistent-argus")));
    }

    #[test]
    fn global_state_reads_whitelisted_keys_only() {
        let home = tempfile::tempdir().unwrap();
        std::fs::write(
            home.path().join(".codex-global-state.json"),
            r#"{"electron-mac-push-deregistration-token":{"t":"secret"},
                "electron-owner-value:electron-saved-workspace-roots:abc":["/w/one","relative"],
                "electron-owner-value:electron-workspace-root-labels:abc":"{\"/w/one\":\"One\"}"}"#,
        )
        .unwrap();
        let ws = read_workspaces(home.path());
        assert_eq!(ws.roots, vec!["/w/one"]);
        assert_eq!(ws.labels.get("/w/one").map(String::as_str), Some("One"));
        assert_eq!(allowed("electron-mac-push-deregistration-token"), None);
        assert_eq!(allowed("electron-saved-workspace-roots-x"), None);
    }
}
