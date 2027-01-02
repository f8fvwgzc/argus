//! Where skills are, and what their `SKILL.md` says about them.

use serde::Serialize;
use std::collections::BTreeSet;
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// The folders that hold skills for every repository.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Places {
    pub home: PathBuf,
    /// `$CODEX_HOME`, or `~/.codex`.
    pub codex: PathBuf,
}

/// Where a skill comes from. An earlier one wins when two have the same name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    /// `.agents/skills` in the repository.
    Repository,
    /// `~/.agents/skills`, and `~/.codex/skills` from before it.
    Yours,
    /// A plugin of Codex.
    Plugin,
    /// Part of Codex.
    Codex,
    /// `/etc/codex/skills`.
    Company,
    /// `~/.claude/skills`.
    Claude,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Skill {
    /// As `$name` calls it in Codex; `plugin:name` in a plugin.
    pub name: String,
    /// What it is for, in one line.
    pub about: String,
    /// Its `SKILL.md`.
    pub path: PathBuf,
    pub source: Source,
    /// It works only when the person calls it by its name.
    pub only_by_name: bool,
}

/// Of a `SKILL.md`, the head stands at the beginning.
const HEAD: u64 = 16 * 1024;
/// Skills read at most, and how deep a folder of them may be.
const SKILLS_MOST: usize = 3000;
const DEEP: usize = 4;

/// The skills that count in `folder`, each name once, by name.
pub fn read(places: &Places, folder: Option<&Path>, claude: bool) -> Vec<Skill> {
    let config = config(&places.codex);
    let mut found = Found::default();
    for dir in folder.into_iter().flat_map(above) {
        found.add(&dir.join(".agents/skills"), Source::Repository, None);
        found.add(&dir.join(".codex/skills"), Source::Repository, None);
    }
    found.add(&places.home.join(".agents/skills"), Source::Yours, None);
    found.add(&places.codex.join("skills"), Source::Yours, None);
    for (plugin, dir) in plugins(&places.codex, &config) {
        found.add(&dir.join("skills"), Source::Plugin, Some(&plugin));
    }
    found.add(&places.codex.join("skills/.system"), Source::Codex, None);
    found.add(Path::new("/etc/codex/skills"), Source::Company, None);
    if claude {
        found.add(&places.home.join(".claude/skills"), Source::Claude, None);
    }
    let off = switched_off(&config);
    let mut skills = found.skills;
    skills.retain(|skill| !off.iter().any(|one| one.is(skill)));
    skills.sort_by(|a, b| (&a.name, a.source).cmp(&(&b.name, b.source)));
    skills.dedup_by(|a, b| a.name == b.name);
    skills
}

/// `folder` and those over it up to its repository's.
fn above(folder: &Path) -> Vec<PathBuf> {
    let whole: Vec<&Path> = folder.ancestors().collect();
    let root = whole.iter().position(|dir| dir.join(".git").exists()).unwrap_or(0);
    whole[..=root].iter().map(|dir| dir.to_path_buf()).collect()
}

#[derive(Default)]
struct Found {
    skills: Vec<Skill>,
    /// The folders read so far, as they really are: a link can lead back.
    seen: BTreeSet<PathBuf>,
}

impl Found {
    fn add(&mut self, dir: &Path, source: Source, plugin: Option<&str>) {
        self.walk(dir, source, plugin, 0);
    }

    fn walk(&mut self, dir: &Path, source: Source, plugin: Option<&str>, depth: usize) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        if !dir.canonicalize().is_ok_and(|real| self.seen.insert(real)) {
            return;
        }
        let mut dirs: Vec<PathBuf> = entries.flatten().map(|entry| entry.path()).collect();
        dirs.sort();
        for dir in dirs {
            // `.system` is read by itself, `.git` and its like never.
            let hidden = dir
                .file_name()
                .is_none_or(|name| name.to_string_lossy().starts_with('.'));
            if hidden || !dir.is_dir() || self.skills.len() >= SKILLS_MOST {
                continue;
            }
            match skill(&dir, source, plugin) {
                Some(skill) => self.skills.push(skill),
                None if depth < DEEP => self.walk(&dir, source, plugin, depth + 1),
                None => {}
            }
        }
    }
}

fn skill(dir: &Path, source: Source, plugin: Option<&str>) -> Option<Skill> {
    let path = dir.join("SKILL.md");
    let mut text = Vec::new();
    let file = std::fs::File::open(&path).ok()?;
    file.take(HEAD).read_to_end(&mut text).ok()?;
    let text = String::from_utf8_lossy(&text);
    let head = head(&text);
    let of = |key: &str| {
        head.iter()
            .find(|(of, _)| of == key)
            .map(|(_, value)| value.as_str())
            .filter(|value| !value.is_empty())
    };
    let name = of("name").map_or_else(
        || dir.file_name().unwrap_or_default().to_string_lossy().into_owned(),
        str::to_string,
    );
    let name = match plugin {
        Some(plugin) if name != plugin => format!("{plugin}:{name}"),
        _ => name,
    };
    // For Codex in a file beside it, for Claude Code in the head.
    let policy = std::fs::read_to_string(dir.join("agents/openai.yaml")).unwrap_or_default();
    let refused = policy
        .lines()
        .any(|line| line.trim().replace(' ', "") == "allow_implicit_invocation:false");
    Some(Skill {
        name,
        about: of("description").unwrap_or_default().to_string(),
        path,
        source,
        only_by_name: refused || of("disable-model-invocation") == Some("true"),
    })
}

/// The entries of the head between two lines `---`, each value in one line. It is YAML, of which
/// skills use little: a word, a text in quotes, and a text over several lines.
fn head(text: &str) -> Vec<(String, String)> {
    let text = text.trim_start_matches('\u{feff}');
    let mut lines = text.lines();
    if lines.next().map(str::trim_end) != Some("---") {
        return Vec::new();
    }
    let mut entries: Vec<(String, String)> = Vec::new();
    for line in lines.take_while(|line| line.trim_end() != "---") {
        let inside = line.starts_with([' ', '\t']) || line.trim().is_empty();
        match (inside, line.split_once(':')) {
            (false, Some((key, value))) if !key.starts_with('#') => {
                entries.push((key.trim().to_string(), value.trim().to_string()));
            }
            (true, _) => {
                if let Some((_, value)) = entries.last_mut() {
                    value.push(' ');
                    value.push_str(line.trim());
                }
            }
            _ => {}
        }
    }
    for (_, value) in &mut entries {
        *value = plain(value);
    }
    entries
}

/// A value without its quotes or its sign for several lines, in one line.
fn plain(value: &str) -> String {
    let value = value.trim();
    let value = match value.split_once(char::is_whitespace) {
        Some((">" | "|" | ">-" | "|-" | ">+" | "|+", rest)) => rest.trim().to_string(),
        _ if value.len() > 1 && value.starts_with('"') && value.ends_with('"') => {
            value[1..value.len() - 1].replace("\\\"", "\"").replace("\\n", " ")
        }
        _ if value.len() > 1 && value.starts_with('\'') && value.ends_with('\'') => {
            value[1..value.len() - 1].replace("''", "'")
        }
        _ => value.to_string(),
    };
    value.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn config(codex: &Path) -> toml::Table {
    let text = std::fs::read_to_string(codex.join("config.toml")).unwrap_or_default();
    text.trim_start_matches('\u{feff}').parse().unwrap_or_default()
}

/// Whether Codex sends its own list of skills: not with `[skills] include_instructions = false`.
pub fn codex_lists(codex: &Path) -> bool {
    let config = config(codex);
    let list = config
        .get("skills")
        .and_then(|skills| skills.get("include_instructions"));
    list.and_then(toml::Value::as_bool).unwrap_or(true)
}

/// The folders of the plugins that are on, of each the newest version.
fn plugins(codex: &Path, config: &toml::Table) -> Vec<(String, PathBuf)> {
    let on = config.get("plugins").and_then(toml::Value::as_table);
    on.into_iter()
        .flatten()
        .filter(|(_, plugin)| plugin.get("enabled").and_then(toml::Value::as_bool) != Some(false))
        .filter_map(|(id, _)| {
            let (name, market) = id.split_once('@')?;
            let plain = |part: &str| !part.is_empty() && !part.contains(['/', '\\']) && !part.starts_with('.');
            if !plain(name) || !plain(market) {
                return None;
            }
            let versions = std::fs::read_dir(codex.join("plugins/cache").join(market).join(name)).ok()?;
            let newest = versions
                .flatten()
                .filter(|version| version.path().is_dir())
                .max_by_key(|version| (version.metadata().and_then(|data| data.modified()).ok(), version.path()))?;
            Some((name.to_string(), newest.path()))
        })
        .collect()
}

/// One entry of `[[skills.config]]` that switches a skill off.
struct SwitchedOff {
    name: Option<String>,
    path: Option<PathBuf>,
}

impl SwitchedOff {
    fn is(&self, skill: &Skill) -> bool {
        let same = |path: &PathBuf| *path == skill.path || skill.path.parent() == Some(path.as_path());
        self.name.as_ref() == Some(&skill.name) || self.path.as_ref().is_some_and(same)
    }
}

fn switched_off(config: &toml::Table) -> Vec<SwitchedOff> {
    let entries = config.get("skills").and_then(|skills| skills.get("config"));
    let entries = entries.and_then(toml::Value::as_array).into_iter().flatten();
    entries
        .filter(|entry| entry.get("enabled").and_then(toml::Value::as_bool) == Some(false))
        .map(|entry| {
            let of = |key: &str| entry.get(key).and_then(toml::Value::as_str);
            SwitchedOff {
                name: of("name").map(str::to_string),
                path: of("path").map(PathBuf::from),
            }
        })
        .collect()
}
