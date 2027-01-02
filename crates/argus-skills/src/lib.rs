//! The registry of the skills on this computer: folders with a `SKILL.md` that say how to do one
//! kind of work. Codex lists them for the model in 2% of its window. With some hundred skills that
//! holds their names at most, and with a small window nothing. Argus reads the same folders, and
//! puts the few skills that fit a message behind it: name, what it is for, and where its file is.
//! The model reads the file when it needs it.
//!
//! Nothing here asks a model or the network, and no skill is ever changed: the person's choices
//! are in Argus's own `skills.json`.

mod choice;
mod fit;
mod read;

pub use choice::{Choices, Patch, State};
pub use fit::{before_block, block, fitting, is_listed, text_of, Index, MOST};
pub use read::{codex_lists, read, Places, Skill, Source};

use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

/// How long the folders are not read again.
const FRESH: Duration = Duration::from_secs(30);
/// Repositories whose own skills are kept at once.
const KEPT: usize = 32;
/// Messages to the models of this computer whose skills are kept.
const DECIDED: usize = 4000;

/// What was found for a folder, and when.
type Seen = (Option<PathBuf>, Instant, Arc<Index>);

/// The skills of this computer for the folders of its repositories, read when they are asked for.
#[derive(Debug)]
pub struct Registry {
    places: Places,
    file: PathBuf,
    /// The choices, and when their file was written that they were read from: `argus skills`
    /// changes it from another process.
    choices: Mutex<(Option<SystemTime>, Choices)>,
    read: Mutex<Vec<Seen>>,
    decided: Mutex<BTreeMap<u64, Option<String>>>,
}

impl Registry {
    /// `data`: Argus's own folder, where the choices are kept.
    pub fn open(places: Places, data: &Path) -> Registry {
        let file = data.join("skills.json");
        Registry {
            choices: Mutex::new((written(&file), Choices::load(&file))),
            places,
            file,
            read: Mutex::default(),
            decided: Mutex::default(),
        }
    }

    pub fn choices(&self) -> Choices {
        let mut known = self.choices.lock().unwrap_or_else(|e| e.into_inner());
        let now = written(&self.file);
        if known.0 != now {
            *known = (now, Choices::load(&self.file));
        }
        known.1.clone()
    }

    /// Changes the choices, in the file first.
    pub fn change(&self, patch: &Patch) -> Result<Choices, String> {
        let mut next = self.choices();
        next.apply(patch)?;
        next.save(&self.file)?;
        Ok(self.choices())
    }

    /// The answer of Argus's API: the choices, and every skill with what is done with it.
    /// `change`: what to change in them first.
    pub fn handle(&self, change: Option<&Value>) -> Result<Value, String> {
        let choices = match change {
            Some(change) => {
                let patch = Patch::deserialize(change).map_err(|e| format!("this cannot be read: {e}"))?;
                self.change(&patch)?
            }
            None => self.choices(),
        };
        let index = self.index(None);
        let skills: Vec<Value> = index
            .skills
            .iter()
            .map(|skill| {
                let mut row = json!(skill);
                row["state"] = json!(choices.of(&skill.name));
                row
            })
            .collect();
        Ok(json!({
            "on": choices.on,
            "claude": choices.claude,
            "codex_list": codex_lists(&self.places.codex),
            "skills": skills,
        }))
    }

    /// The skills that count in `folder` (its repository's own ones too), ready to be searched.
    pub fn index(&self, folder: Option<&Path>) -> Arc<Index> {
        let choices = self.choices();
        let key = folder.map(Path::to_path_buf);
        let known = |read: &Vec<(Option<PathBuf>, Instant, Arc<Index>)>| {
            read.iter()
                .find(|(of, at, index)| *of == key && at.elapsed() < FRESH && index.claude == choices.claude)
                .map(|(_, _, index)| index.clone())
        };
        if let Some(index) = known(&self.read.lock().unwrap_or_else(|e| e.into_inner())) {
            return index;
        }
        // Read without the lock: another request need not wait for a slow disk.
        let mut index = Index::new(read(&self.places, folder, choices.claude));
        index.claude = choices.claude;
        let index = Arc::new(index);
        let mut read = self.read.lock().unwrap_or_else(|e| e.into_inner());
        read.retain(|(of, _, _)| *of != key);
        if read.len() >= KEPT {
            read.remove(0);
        }
        read.push((key, Instant::now(), index.clone()));
        index
    }

    /// What goes behind a message of the person's in `folder`: the skills that fit it, and with
    /// the `first` message of a conversation the ones they always want. `listed`: what the
    /// conversation says about skills already. `None`: the message goes as it is.
    pub fn for_message(&self, folder: Option<&Path>, text: &str, first: bool, listed: &str) -> Option<String> {
        let choices = self.choices();
        if !choices.on {
            return None;
        }
        let index = self.index(folder);
        let skills = fitting(&index, &choices, text, first);
        let skills: Vec<&Skill> = skills.into_iter().filter(|skill| !is_listed(skill, listed)).collect();
        block(&skills)
    }

    /// [`Registry::for_message`] for a model that cannot open files outside of the repository:
    /// the text of the best skill stands behind them.
    pub fn with_text(&self, folder: &Path, text: &str, first: bool) -> Option<String> {
        let choices = self.choices();
        let index = self.index(Some(folder));
        let skills = fitting(&index, &choices, text, first);
        let best = skills.first().filter(|_| choices.on)?;
        let told = std::fs::read_to_string(&best.path).ok()?;
        Some(text_of(best, &told))
    }

    /// [`Registry::for_message`] for a conversation that is sent whole every time and that nobody
    /// keeps a record of: what was decided for the message `key` stays, so the same conversation
    /// gives the same bytes again.
    pub fn once(&self, key: u64, decide: impl FnOnce() -> Option<String>) -> Option<String> {
        let kept = |decided: &BTreeMap<u64, Option<String>>| decided.get(&key).cloned();
        if let Some(known) = kept(&self.decided.lock().unwrap_or_else(|e| e.into_inner())) {
            return known;
        }
        let new = decide();
        let mut decided = self.decided.lock().unwrap_or_else(|e| e.into_inner());
        if decided.len() >= DECIDED {
            decided.clear();
        }
        decided.entry(key).or_insert(new).clone()
    }
}

fn written(file: &Path) -> Option<SystemTime> {
    std::fs::metadata(file).and_then(|data| data.modified()).ok()
}

#[cfg(test)]
mod tests;
