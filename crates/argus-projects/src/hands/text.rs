//! The text of one file in three forms: as it is on the disk, as it is shown, without the values
//! that are hidden, and what the agent knows of it.
//!
//! Whether a text is there is always asked of the form that is shown. Else somebody finds a hidden
//! value by asking for one letter after the other.

use super::disk::No;
use super::paths::{folded, is_same_text, path, shown};
use super::repository::{above, Kind, Tracked};
use super::{Hands, Mask, FAILED, FAILED_HERE};
use crate::commit::{holds_key, looks_secret};
use argus_core::stable_id;
use std::collections::{BTreeMap, HashMap};
use std::ops::Bound;

/// A larger file is not read.
pub(super) const MAX_READ: u64 = 4 << 20;
/// The room of one answer, counted by [`room`]. Codex hands on 40,000 bytes of what a script
/// prints and takes the middle out of the rest. Claude Code writes a longer answer into a file
/// of the member's computer, which the agent cannot open: a turn here has no tool for that.
pub(super) const ANSWER: usize = 36_000;
/// What stands before the text of some files and is no part of it.
pub(super) const MARK: char = '\u{feff}';
/// Files with the same name elsewhere that are told.
const SUGGESTED: usize = 3;

/// The bytes `text` has as JSON, as the model of Codex reads it.
pub(super) fn room(text: &str) -> usize {
    let escaped = |byte: &u8| matches!(byte, b'"' | b'\\' | b'\n' | b'\t' | b'\r');
    text.len() + text.as_bytes().iter().filter(|byte| escaped(byte)).count()
}

/// What the agent has seen of a file.
#[derive(Debug, Clone, Default)]
pub(super) struct Known {
    /// Which text it was.
    pub id: String,
    /// All of it, and nothing in it was hidden.
    pub whole: bool,
    /// The lines it has read, from and to, in their order.
    pub read: Vec<(usize, usize)>,
}

impl Known {
    /// The lines `from` to `to` were read as well.
    pub(super) fn add(&mut self, from: usize, to: usize) {
        self.read.push((from, to));
        self.read.sort_unstable();
        let mut joined: Vec<(usize, usize)> = Vec::new();
        for (from, to) in self.read.drain(..) {
            match joined.last_mut() {
                Some(last) if from <= last.1 + 1 => last.1 = last.1.max(to),
                _ => joined.push((from, to)),
            }
        }
        self.read = joined;
    }

    /// The first line of `all` that was not read.
    pub(super) fn missing(&self, all: usize) -> Option<usize> {
        let next = match self.read.first() {
            Some((1, to)) => to + 1,
            _ => 1,
        };
        (next <= all).then_some(next)
    }
}

/// A file that was read here.
pub(super) struct Seen {
    pub path: String,
    pub mode: u32,
    /// As it is on the disk. Signs that are no text are replaced, see `is_text`.
    pub text: String,
    /// Whether `text` is exactly what is on the disk.
    pub is_text: bool,
    /// The same without the values that are hidden.
    pub shown: String,
}

impl Seen {
    pub(super) fn id(&self) -> String {
        stable_id(&[&self.text])
    }

    pub(super) fn hides(&self) -> bool {
        self.shown != self.text
    }

    /// Which lines are not shown as they are, or `None` when the two forms cannot be laid side
    /// by side.
    pub(super) fn hidden(&self) -> Option<Vec<bool>> {
        let count = |text: &str| text.matches('\n').count();
        let lines = self.text.split('\n').zip(self.shown.split('\n'));
        (count(&self.text) == count(&self.shown)).then(|| lines.map(|(is, shown)| is != shown).collect())
    }
}

/// The lines of a text, without what ends them and without the empty one behind the last break.
pub(super) fn lines_of(text: &str) -> Vec<&str> {
    let text = text.strip_prefix(MARK).unwrap_or(text);
    let mut lines: Vec<&str> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    if lines.last() == Some(&"") {
        lines.pop();
    }
    lines
}

/// Whether everything that was hidden in the text `before` is hidden in `after` too, each given
/// as it is and as it is shown. What is hidden can depend on the lines around it and on the name
/// of the file, so a change next to a value could bring it to light.
pub(super) fn stays_hidden(before: (&str, &str), after: (&str, &str)) -> bool {
    let hidden = |(is, shown): (&str, &str)| -> Option<HashMap<(String, String), usize>> {
        let (is, shown): (Vec<&str>, Vec<&str>) = (is.split('\n').collect(), shown.split('\n').collect());
        let mut found = HashMap::new();
        for (is, shown) in is.iter().zip(&shown).filter(|(is, shown)| is != shown) {
            *found.entry((is.to_string(), shown.to_string())).or_default() += 1;
        }
        (is.len() == shown.len()).then_some(found)
    };
    if before.0 == before.1 {
        return true;
    }
    let (Some(before), Some(after)) = (hidden(before), hidden(after)) else {
        return false;
    };
    before
        .iter()
        .all(|(line, times)| after.get(line).is_some_and(|now| now >= times))
}

/// A number as people write it: `1,240`.
pub(super) fn number(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (at, digit) in digits.chars().enumerate() {
        if at > 0 && (digits.len() - at).is_multiple_of(3) {
            out.push(',');
        }
        out.push(digit);
    }
    out
}

/// `1 file`, `1,240 files`.
pub(super) fn count(n: usize, one: &str) -> String {
    match n {
        1 => format!("1 {one}"),
        n => format!("{} {one}s", number(n)),
    }
}

/// The files below `folder`, `""` for all.
pub(super) fn below<'a, T>(files: &'a BTreeMap<String, T>, folder: &str) -> impl Iterator<Item = (&'a String, &'a T)> {
    let front = match folder {
        "" => String::new(),
        folder => format!("{folder}/"),
    };
    let from = (Bound::Included(front.clone()), Bound::Unbounded);
    files.range(from).take_while(move |(path, _)| path.starts_with(&front))
}

/// The end of a file name that is shown to say that a file cannot be opened.
pub(super) fn secret(path: &str) -> String {
    format!(
        "A file with a name like {} often holds passwords or keys, so it is not shown here. Ask a person who has the \
         repository.",
        shown(path)
    )
}

impl Hands {
    /// The answer when something failed here: the reason can name places on this computer.
    pub(super) fn or_failed<T>(&self, result: anyhow::Result<T>) -> Result<T, String> {
        result.map_err(|_| self.failed())
    }

    fn failed(&self) -> String {
        if self.own { FAILED_HERE } else { FAILED }.to_string()
    }

    /// Why the file `path` is not opened, for the agent.
    pub(super) fn why_not(&self, no: No, path: &str) -> String {
        let name = shown(path);
        match no {
            No::Missing => format!("There is no file {name} here any more."),
            No::Link => {
                // Where it leads is part of the repository. A full path would be one of this computer.
                let to = self.root.link(path).filter(|to| !to.starts_with('/'));
                let to = to.map(|to| format!(" to {}", shown(&to))).unwrap_or_default();
                format!(
                    "{name} is a link{to}, or lies behind one. Links are not followed here. Use the path of the file \
                     itself."
                )
            }
            No::Below => format!("{name} lies below a file, not below a folder. Look with list_files."),
            No::Folder => format!("{name} is a folder. Use list_files with `folder` to see what is in it."),
            No::Strange => format!("{name} is no file with a text."),
            No::Repository => format!("{name} is in a repository of its own, which cannot be reached here."),
            No::Taken => format!("There is something at {name} already."),
            No::Failed => self.failed(),
        }
    }

    /// How the file or folder that a Mac finds under `path` is written, when git tracks it or
    /// this turn made it.
    pub(super) fn written(&self, tracked: &Tracked, path: &str) -> Option<String> {
        let name = folded(path);
        let known = tracked.written.get(&name).cloned();
        known.or_else(|| {
            let turn = self.turn();
            let made = turn.made.iter();
            let mut all = made.flat_map(|one| std::iter::once(one.as_str()).chain(above(one)));
            let found = all.find(|one| folded(one) == name);
            found.map(String::from)
        })
    }

    /// The path of the file that `given` names, as it is written here. An error, with what to do
    /// instead, when git does not track it and this turn did not make it: whether there is one all
    /// the same is not said.
    pub(super) fn find(&self, given: &str) -> Result<String, String> {
        let path = path(given)?;
        if path.is_empty() {
            return Err("Give the path of a file, for example src/app.ts. list_files shows them.".into());
        }
        if looks_secret(&path) {
            return Err(secret(&path));
        }
        let tracked = self.or_failed(self.tracked())?;
        let is_file = |path: &str| tracked.files.get(path) == Some(&Kind::File) || self.turn().made.contains(path);
        if is_file(&path) {
            return Ok(path);
        }
        let name = shown(&path);
        for one in std::iter::once(path.as_str()).chain(above(&path)) {
            match tracked.files.get(one) {
                Some(Kind::Link) => return Err(self.why_not(No::Link, one)),
                Some(Kind::Repository) => return Err(self.why_not(No::Repository, one)),
                Some(Kind::File) => return Err(self.why_not(No::Below, &path)),
                None => {}
            }
        }
        if self.is_folder(&tracked, &path) {
            return Err(self.why_not(No::Folder, &path));
        }
        if let Some(written) = self.written(&tracked, &path) {
            if is_same_text(&written, &path) && is_file(&written) {
                return Ok(written);
            }
            return Err(format!(
                "There is no {name} here, but {}. Capitals count.",
                shown(&written)
            ));
        }
        let of = |path: &str| folded(path.rsplit('/').next().unwrap_or(path));
        let wanted = of(&path);
        let others = tracked.files.keys().filter(|one| of(one) == wanted);
        let others: Vec<String> = others.take(SUGGESTED).map(|one| shown(one)).collect();
        Err(match others[..] {
            [] => format!("There is no file {name} that git tracks. Look for its name with list_files and `match`."),
            _ => format!("There is no file {name}. There is {}.", others.join(", ")),
        })
    }

    pub(super) fn is_folder(&self, tracked: &Tracked, path: &str) -> bool {
        let front = format!("{path}/");
        below(&tracked.files, path).next().is_some() || self.turn().made.iter().any(|made| made.starts_with(&front))
    }

    /// Read the file `path`, which [`Hands::find`] gave.
    pub(super) fn see(&self, path: &str, mask: Mask) -> Result<Seen, String> {
        let name = shown(path);
        let (raw, mode) = self.root.read(path, MAX_READ).map_err(|no| self.why_not(no, path))?;
        let raw = raw.ok_or_else(|| {
            format!(
                "{name} is larger than {} MB, and such a file is not read here. Go on without it.",
                MAX_READ >> 20
            )
        })?;
        if holds_key(path, &raw) {
            return Err(format!(
                "{name} holds a private key, so it is not shown here. Ask a person who has the repository."
            ));
        }
        if raw.contains(&0) {
            return Err(format!("{name} is not a text file, so it cannot be read here."));
        }
        let (text, is_text) = match String::from_utf8(raw) {
            Ok(text) => (text, true),
            Err(e) => (String::from_utf8_lossy(e.as_bytes()).into_owned(), false),
        };
        Ok(Seen {
            path: path.to_string(),
            mode,
            shown: mask(path, &text),
            text,
            is_text,
        })
    }
}
