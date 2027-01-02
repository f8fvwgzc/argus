//! What the person decided about their skills.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// What is done with one skill.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    /// Named behind a message it fits.
    #[default]
    Auto,
    /// Named behind the first message of every conversation.
    Always,
    /// Never named. `$name` still works in Codex.
    Off,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choices {
    /// Argus names the skills that fit a message.
    pub on: bool,
    /// The skills of Claude Code (`~/.claude/skills`) count too.
    pub claude: bool,
    /// The skills that are not [`State::Auto`], by name.
    pub skills: BTreeMap<String, State>,
}

impl Default for Choices {
    fn default() -> Self {
        Choices {
            on: true,
            claude: false,
            skills: BTreeMap::new(),
        }
    }
}

/// A change of the choices; what is left out stays.
#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Patch {
    pub on: Option<bool>,
    pub claude: Option<bool>,
    pub skills: BTreeMap<String, State>,
}

/// So many skills can be named with every conversation: more would be the long list again.
const ALWAYS_MOST: usize = 5;

impl Choices {
    /// A file that cannot be read counts as none: the message goes on without skills of it.
    pub fn load(file: &Path) -> Choices {
        let text = std::fs::read(file).unwrap_or_default();
        serde_json::from_slice(&text).unwrap_or_default()
    }

    pub fn save(&self, file: &Path) -> Result<(), String> {
        let text = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        let failed = |e: std::io::Error| format!("cannot write {}: {e}", file.display());
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir).map_err(failed)?;
        }
        let new = file.with_extension("json.new");
        std::fs::write(&new, text).map_err(failed)?;
        std::fs::rename(&new, file).map_err(failed)
    }

    pub fn apply(&mut self, patch: &Patch) -> Result<(), String> {
        self.on = patch.on.unwrap_or(self.on);
        self.claude = patch.claude.unwrap_or(self.claude);
        for (name, state) in &patch.skills {
            match state {
                State::Auto => self.skills.remove(name),
                other => self.skills.insert(name.clone(), *other),
            };
        }
        let always = self.skills.values().filter(|state| **state == State::Always).count();
        if always > ALWAYS_MOST && patch.skills.values().any(|state| *state == State::Always) {
            return Err(format!(
                "at most {ALWAYS_MOST} skills can be named in every conversation; set one of them back first"
            ));
        }
        Ok(())
    }

    pub fn of(&self, name: &str) -> State {
        self.skills.get(name).copied().unwrap_or_default()
    }
}
