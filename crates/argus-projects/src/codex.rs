//! What Codex's own settings say about folders: the trusted folders of
//! `config.toml`, its worktree root, and the desktop app's saved workspace
//! roots and their labels. Read-only.
//!
//! `.codex-global-state.json` also holds a push token, so only whitelisted
//! keys are kept: every other value is skipped while parsing and never held.

use crate::checkout;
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

#[derive(Default, Deserialize)]
struct Provider {
    #[serde(default)]
    requires_openai_auth: bool,
    env_key: Option<String>,
}

/// The model provider `config.toml` in the Codex home sets.
fn model_provider(home: &Path) -> Option<(String, Provider)> {
    #[derive(Deserialize)]
    struct Profile {
        model_provider: Option<String>,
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
    let name = profile.and_then(|p| p.model_provider).or(file.model_provider)?;
    let provider = file.model_providers.remove(&name).unwrap_or_default();
    Some((name, provider))
}

/// The model provider `config.toml` in the Codex home sets, when Codex reaches
/// it without a sign-in at OpenAI: one with a key of its own, or a local one.
pub fn own_model_provider(home: &Path) -> Option<String> {
    let (name, provider) = model_provider(home)?;
    (name != "openai" && !provider.requires_openai_auth).then_some(name)
}

/// The variable from which Codex takes the key of its model provider.
pub fn provider_key(home: &Path) -> Option<String> {
    model_provider(home)?.1.env_key
}

/// Whether `config.toml` in the Codex home has Codex start Argus's graph tools
/// as a program (`command = …`), as older versions of Argus set it up. Codex
/// refuses to start when such an entry is given an address as well.
pub fn starts_graph_tools(home: &Path) -> bool {
    settings(&home.join("config.toml")).is_some_and(|config| starts_them(&config))
}

/// The same for the settings that the project of `dir` has itself.
pub fn project_starts_graph_tools(dir: &Path) -> bool {
    own_settings(dir).any(|config| starts_them(&config))
}

fn starts_them(config: &toml::Table) -> bool {
    let command = |config: &toml::Table| config.get("mcp_servers")?.get("local_graph")?.get("command").cloned();
    command(config).is_some()
}

fn settings(file: &Path) -> Option<toml::Table> {
    std::fs::read_to_string(file).ok()?.parse().ok()
}

/// The key of Codex's config with the tokens at which it compacts a conversation.
pub const COMPACT_LIMIT: &str = "model_auto_compact_token_limit";

/// Whether the settings in the Codex home `home` trust `dir`, `None` when nobody
/// has decided.
pub fn trusts(home: &Path, dir: &Path) -> Option<bool> {
    let config = settings(&home.join("config.toml"))?;
    let projects = config.get("projects")?;
    trusted_by(dir, |dir| projects.get(dir)?.get("trust_level")?.as_str())
}

/// The same with settings that are read already: `level` is what they say of a
/// folder. Codex looks for the folder itself and for the main checkout of its
/// repository.
pub fn trusted_by<'a>(dir: &Path, level: impl Fn(&str) -> Option<&'a str>) -> Option<bool> {
    let git = checkout::repository(dir);
    let main = git.as_deref().and_then(Path::parent).map(Path::to_path_buf);
    let places = [dir.canonicalize().ok(), Some(dir.to_path_buf()), main];
    let level = |dir: PathBuf| level(dir.to_str()?).map(|level| level == "trusted");
    places.into_iter().flatten().find_map(level)
}

/// The compaction limit that the project of `dir` sets itself.
pub fn compact_limit(dir: &Path) -> Option<u64> {
    own(dir, COMPACT_LIMIT)?.as_integer()?.try_into().ok()
}

/// Whether the project of `dir` has a model answer Codex's questions in place of
/// the user.
pub fn model_reviews(dir: &Path) -> bool {
    own(dir, "approvals_reviewer").is_some_and(|who| who.as_str() != Some("user"))
}

/// The model and the level of reasoning that Codex's settings name, each `None` where
/// they leave it to Codex: `config.toml` in the Codex home, and before it what `project`
/// sets itself, for one that Codex trusts.
pub fn own_model(home: &Path, project: Option<&Path>) -> (Option<String>, Option<String>) {
    let users = settings(&home.join("config.toml")).unwrap_or_default();
    // Versions that still have profiles in this file go by the chosen one first.
    let chosen = users.get("profile").and_then(toml::Value::as_str);
    let profile = chosen.and_then(|name| users.get("profiles")?.get(name)?.as_table().cloned());
    let projects = project.into_iter().flat_map(own_settings);
    let layers: Vec<toml::Table> = profile.into_iter().chain(projects).chain([users]).collect();
    let named = |key: &str| {
        let name = layers.iter().find_map(|layer| layer.get(key))?.as_str()?;
        Some(name.to_string()).filter(|name| !name.is_empty())
    };
    (named("model"), named("model_reasoning_effort"))
}

/// Whether the project of `dir` sets anything for Codex itself.
pub fn has_own_settings(dir: &Path) -> bool {
    own_settings(dir).any(|settings| !settings.is_empty())
}

/// What the project of `dir` sets itself for `key`. What Codex is started with
/// would win over it.
fn own(dir: &Path, key: &str) -> Option<toml::Value> {
    own_settings(dir).find_map(|mut config| config.remove(key))
}

/// The settings that the project of `dir` has itself, those that count most first.
/// Looks where Codex does: in the `.codex` of `dir` and of the folders above it, up
/// to the one with `.git`. They count only in a project that Codex trusts.
fn own_settings(dir: &Path) -> impl Iterator<Item = toml::Table> + '_ {
    let above = dir.ancestors().position(|folder| folder.join(".git").exists());
    let folders = dir.ancestors().take(above.unwrap_or(0) + 1);
    folders.filter_map(|folder| settings(&folder.join(".codex/config.toml")))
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
        assert_eq!(provider_key(home.path()).as_deref(), Some("AZURE_KEY"));
        assert_eq!(own("model_provider = \"ollama\"\n").as_deref(), Some("ollama"));
        assert_eq!(provider_key(home.path()), None);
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
    fn the_model_is_the_one_that_codex_goes_by() {
        let temp = tempfile::tempdir().unwrap();
        let (home, repo) = (temp.path().join("codex"), temp.path().join("repo"));
        for folder in [&home, &repo.join(".git"), &repo.join(".codex")] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let write = |file: PathBuf, text: &str| std::fs::write(file, text).unwrap();
        let of = |project: Option<&Path>| {
            let (model, effort) = own_model(&home, project);
            (model.unwrap_or_default(), effort.unwrap_or_default())
        };
        let is = |model: &str, effort: &str| (model.to_string(), effort.to_string());
        assert_eq!(of(Some(&repo)), is("", ""), "no settings");
        assert!(!has_own_settings(&repo));
        write(
            home.join("config.toml"),
            "model = \"a\"\nmodel_reasoning_effort = \"low\"\n",
        );
        assert_eq!(of(None), is("a", "low"));
        write(repo.join(".codex/config.toml"), "model = \"b\"\n");
        assert_eq!((of(None), of(Some(&repo))), (is("a", "low"), is("b", "low")));
        assert!(has_own_settings(&repo));
        let work = "profile = \"work\"\nmodel = \"a\"\n[profiles.work]\nmodel = \"c\"\n";
        write(home.join("config.toml"), work);
        assert_eq!(of(None), is("c", ""));
        write(home.join("config.toml"), "model = 7\n[x\n");
        assert_eq!(of(None), is("", ""), "not TOML");
    }

    #[test]
    fn a_folder_is_trusted_by_its_own_name_or_its_repositorys() {
        let temp = tempfile::tempdir().unwrap();
        // As Codex writes it down.
        let top = temp.path().canonicalize().unwrap();
        let (home, repo) = (top.join("codex"), top.join("repo"));
        let deep = repo.join("crates/one");
        for folder in [&home, &deep] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let mut git = std::process::Command::new("git");
        assert!(git.args(["init", "-q"]).current_dir(&repo).status().unwrap().success());
        assert_eq!(trusts(&home, &repo), None, "no settings");
        let set = |config: String| std::fs::write(home.join("config.toml"), config).unwrap();
        let of = |folder: &Path, level: &str| format!("[projects.{folder:?}]\ntrust_level = \"{level}\"\n");
        for (config, folders) in [
            ("model = \"x\"\n".to_string(), [None, None]),
            ("not toml".to_string(), [None, None]),
            (of(&repo, "trusted"), [Some(true), Some(true)]),
            (of(&repo, "untrusted"), [Some(false), Some(false)]),
            (of(&deep, "trusted"), [None, Some(true)]),
            (
                of(&deep, "untrusted") + &of(&repo, "trusted"),
                [Some(true), Some(false)],
            ),
            (of(&top, "trusted"), [None, None]),
        ] {
            set(config.clone());
            assert_eq!([trusts(&home, &repo), trusts(&home, &deep)], folders, "{config}");
        }
    }

    #[test]
    fn a_projects_own_compaction_limit_is_found_where_codex_finds_it() {
        let temp = tempfile::tempdir().unwrap();
        let (outer, repo) = (temp.path(), temp.path().join("repo"));
        let deep = repo.join("crates/one");
        std::fs::create_dir_all(&deep).unwrap();
        let set = |folder: &Path, config: &str| {
            std::fs::create_dir_all(folder.join(".codex")).unwrap();
            std::fs::write(folder.join(".codex/config.toml"), config).unwrap();
        };
        let limit = "model_auto_compact_token_limit = 100000\n";
        // Without git only the folder itself counts.
        set(&repo, limit);
        assert_eq!((compact_limit(&repo), compact_limit(&deep)), (Some(100_000), None));
        // In a worktree `.git` is a file.
        std::fs::write(repo.join(".git"), "gitdir: /elsewhere\n").unwrap();
        assert_eq!(compact_limit(&deep), Some(100_000));
        set(&deep, "model_auto_compact_token_limit = 200000\n");
        let both = (compact_limit(&repo), compact_limit(&deep));
        assert_eq!(both, (Some(100_000), Some(200_000)), "the nearer one counts");
        set(&deep, "");
        set(outer, limit);
        for other in [
            "",
            "model = \"x\"\n",
            "[tui]\nmodel_auto_compact_token_limit = 1\n",
            "not toml",
        ] {
            set(&repo, other);
            assert_eq!(compact_limit(&deep), None, "{other}");
        }
    }

    #[test]
    fn a_project_may_have_a_model_answer_in_place_of_the_user() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir(repo.path().join(".codex")).unwrap();
        assert!(!model_reviews(repo.path()), "no settings");
        for (config, reviews) in [
            ("model = \"x\"\n", false),
            ("approvals_reviewer = \"user\"\n", false),
            ("approvals_reviewer = \"auto_review\"\n", true),
            ("approvals_reviewer = \"guardian_subagent\"\n", true),
        ] {
            std::fs::write(repo.path().join(".codex/config.toml"), config).unwrap();
            assert_eq!(model_reviews(repo.path()), reviews, "{config}");
        }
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
        // A project can do the same, in a folder of its own or in the one with `.git`.
        let inner = home.path().join("web");
        for folder in [".git", ".codex", "web/.codex"] {
            std::fs::create_dir_all(home.path().join(folder)).unwrap();
        }
        assert!(!project_starts_graph_tools(&inner));
        std::fs::write(inner.join(".codex/config.toml"), "[mcp_servers.docs]\nurl = \"x\"\n").unwrap();
        std::fs::write(home.path().join(".codex/config.toml"), entry).unwrap();
        assert!(project_starts_graph_tools(&inner));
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
