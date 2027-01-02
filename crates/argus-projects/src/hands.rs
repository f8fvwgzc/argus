//! The tools with which an agent reads and changes a repository here: one folder, and nothing
//! outside. Two kinds of agents have them: that of another member, in a folder that Argus made
//! for it ([`Hands::new`]), and Argus's own one on the computer of its user ([`Hands::own`]).
//!
//! What the agent sends can be from anybody: each argument is taken for the word of somebody who
//! wants out of the folder ([`paths`], [`disk`]). It sees the files that git tracks and those that
//! its turn made. Of a file whose name or text says that it holds a key it sees nothing, and
//! elsewhere the caller's `mask` hides the values. So that nobody finds out such a value by
//! guessing, a search and a change look at the text without it ([`text`]), and no change may
//! bring to light what was hidden before.
//!
//! No program is started but git, and git starts none ([`repository`]).

mod change;
mod changes;
mod disk;
mod look;
pub(crate) mod paths;
mod repository;
#[cfg(all(test, unix))]
mod tests;
mod text;
mod tools;

use crate::bundle::is_commit_id;
use crate::place::Place;
use crate::quiet::Quiet;
use crate::ProjectInfo;
use anyhow::{bail, Context, Result};
use disk::Root;
use repository::Tracked;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tools::Args;

pub use tools::tools;

/// What takes the values out of the text of a file (path, text).
type Mask<'a> = &'a dyn Fn(&str, &str) -> String;

/// What an agent is told when something here did not work: why is for nobody else.
pub const FAILED: &str =
    "This did not work on the other computer. Try it once more. If it fails again, tell the person \
                      you work for.";
/// The same for one that works on the computer of its own user.
const FAILED_HERE: &str = "This did not work. Try it once more. If it fails again, say so in your answer.";
const GONE: &str = "The folder on the other computer is not there any more. Stop, and tell the person you work for.";
const GONE_HERE: &str = "The folder is not there any more. Stop, and say so in your answer.";
/// New files that git does not track, of a folder in which a person works too. With more of them
/// somebody forgot to tell git what to ignore.
const UNTRACKED: usize = 2_000;

/// One folder in the hands of an agent, for one turn.
pub struct Hands {
    place: Place,
    root: Root,
    git: Quiet,
    start: Option<String>,
    began: String,
    write: bool,
    /// The agent is that of the user of this computer.
    own: bool,
    /// The room of one answer, counted by [`text::room`].
    answer: AtomicUsize,
    calls: AtomicU64,
    /// What git tracked when it was asked last.
    tracked: Mutex<Option<Arc<Tracked>>>,
    /// Held while a file is changed: one at a time, from the look at it until it is written.
    changing: Mutex<()>,
    turn: Mutex<Turn>,
}

/// What a turn has done until now.
#[derive(Default)]
struct Turn {
    /// The files it made, which git does not track.
    made: BTreeSet<String>,
    /// The files it changed, made, moved or deleted.
    touched: HashSet<String>,
    bytes: u64,
    /// What it knows of the files.
    known: HashMap<String, text::Known>,
    /// How many changes there were.
    changes: u64,
}

/// What a turn did, for the lists people see. No path and no text is in it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Numbers {
    pub calls: u64,
    /// Files it changed, made, moved or deleted, each counted once.
    pub files: u32,
    pub bytes_written: u64,
}

impl Hands {
    /// `folder`: a worktree that Argus made. `start`: the commit its branch began at, for
    /// `show_changes`; `None` where there is no branch. `began`: the commit the turn began at.
    pub fn new(project: &ProjectInfo, folder: &Path, start: Option<&str>, began: &str, write: bool) -> Result<Hands> {
        if !start.iter().chain([&began]).all(|id| is_commit_id(id)) {
            bail!("a commit is missing to compare with");
        }
        let place = Place::of(&project.root, folder)?;
        // There a person works.
        if place.is_main() {
            bail!("{} is not a copy that Argus made", folder.display());
        }
        Hands::at(place, start.map(String::from), began.to_string(), write, false)
    }

    /// A folder of the user whose own agent works: a worktree, or the main folder for a turn that
    /// only reads. `against`: what its branch is compared with, such as `origin/main`. The agent
    /// sees the new files too that git does not track yet, whoever made them.
    pub fn own(project: &ProjectInfo, folder: &Path, against: Option<&str>, write: bool) -> Result<Hands> {
        let place = Place::of(&project.root, folder)?;
        if write && place.is_main() {
            bail!("{} is not a copy that Argus made", folder.display());
        }
        let git = Quiet::in_place(&place, repository::LIMIT)?;
        let commit = |name: &str| -> Option<String> {
            let name = format!("{name}^{{commit}}");
            let said = git.text(&["rev-parse", "--verify", "--quiet", "--end-of-options", &name]);
            said.ok().map(|id| id.trim().to_string()).filter(|id| is_commit_id(id))
        };
        let began = commit("HEAD").context("there is no commit in this folder yet")?;
        let start = against.and_then(commit);
        let hands = Hands::at(place, start, began, write, true)?;
        hands.notice()?;
        Ok(hands)
    }

    fn at(place: Place, start: Option<String>, began: String, write: bool, own: bool) -> Result<Hands> {
        let root = Root::open(&place.folder).context("cannot open the folder")?;
        let hands = Hands {
            git: Quiet::in_place(&place, repository::LIMIT)?,
            place,
            root,
            start,
            began,
            write,
            own,
            answer: AtomicUsize::new(text::ANSWER),
            calls: AtomicU64::new(0),
            tracked: Mutex::default(),
            changing: Mutex::default(),
            turn: Mutex::default(),
        };
        if write {
            hands.clear_parts()?;
        }
        Ok(hands)
    }

    /// Give answers of at most `bytes`, for a model that has no room for longer ones. They end at a
    /// whole line and say how to go on, and what was not given does not count as read.
    pub fn narrow(&self, bytes: usize) {
        self.answer.store(bytes.min(text::ANSWER), Ordering::Relaxed);
    }

    fn answer(&self) -> usize {
        self.answer.load(Ordering::Relaxed)
    }

    /// The same with the new files that an earlier turn left here, one that was cut: git does not
    /// track them, and they count as made by this turn. Only for a folder in which nobody but
    /// the agent of one member works.
    pub fn goes_on(self) -> Result<Hands> {
        self.notice()?;
        Ok(self)
    }

    /// Look which new files there are by now that git does not track. Something else than these
    /// tools made them, such as a command.
    pub fn notice(&self) -> Result<()> {
        let mut left = self.untracked()?;
        if left.is_empty() {
            return Ok(());
        }
        if self.own {
            left.truncate(UNTRACKED);
        }
        let tracked = self.tracked()?;
        let is_one = |path: &&str| {
            paths::path(path).is_ok_and(|same| same == *path)
                && paths::may_make(path).is_ok()
                && !tracked.files.contains_key(*path)
                && self.root.file(path).is_ok()
        };
        let made: Vec<&str> = left.iter().map(String::as_str).filter(is_one).collect();
        self.turn().made = made.into_iter().map(String::from).collect();
        Ok(())
    }

    /// The new files of this turn that git does not track yet, by their paths.
    #[cfg(test)]
    fn made(&self) -> Vec<String> {
        self.turn().made.iter().cloned().collect()
    }

    /// One call: `tool` is a name of [`tools`], `args` is what the agent sent. `mask` gives the
    /// text of a file (path, text) without the secret values in it, and every text that leaves
    /// goes through it. The answer, or a sentence for the agent that says what to do instead.
    /// Several calls can come at the same time.
    pub fn call(&self, tool: &str, args: &Value, mask: &dyn Fn(&str, &str) -> String) -> Result<String, String> {
        self.calls.fetch_add(1, Ordering::Relaxed);
        let args = Args::of(tool, args, self.write)?;
        if self.still_there().is_err() {
            return Err(if self.own { GONE_HERE } else { GONE }.into());
        }
        match tool {
            "list_files" => self.list_files(&args),
            "read_file" => self.read_file(&args, mask),
            "search_text" => self.search_text(&args, mask),
            "show_changes" => self.show_changes(&args, mask),
            "write_file" => self.write_file(&args, mask),
            "edit_file" => self.edit_file(&args, mask),
            "delete_file" => self.delete_file(&args),
            _ => self.move_file(&args, mask),
        }
    }

    pub fn numbers(&self) -> Numbers {
        let turn = self.turn();
        Numbers {
            calls: self.calls.load(Ordering::Relaxed),
            files: u32::try_from(turn.touched.len()).unwrap_or(u32::MAX),
            bytes_written: turn.bytes,
        }
    }

    fn turn(&self) -> MutexGuard<'_, Turn> {
        self.turn.lock().unwrap_or_else(PoisonError::into_inner)
    }
}
