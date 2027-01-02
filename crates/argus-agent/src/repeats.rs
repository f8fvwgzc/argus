//! What a change adds, beside what was there already and comes closest. A new
//! function that repeats an old one in other words is found by no rule: these
//! are candidates for the reviewer to judge, and the text says so.

use crate::git::{Change, Repo};
use crate::text::one_line;
use crate::tools::Bench;
use crate::HostRef;
use anyhow::Result;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::Duration;

/// A file that the change adds or edits, in the version under review.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    pub path: String,
    pub text: String,
    /// The file in the base version; `None` when it was not there.
    pub before: Option<String>,
}

/// A function or a table that the change adds, with the closest ones there were.
#[derive(Debug, Clone, PartialEq)]
pub struct Nearby {
    pub what: &'static str,
    pub name: String,
    pub file: String,
    pub line: i64,
    pub near: Vec<Existing>,
}

/// Something that the folder of the code graph has.
#[derive(Debug, Clone, PartialEq)]
pub struct Existing {
    pub name: String,
    pub file: String,
    /// Its lines in that folder. They may be others in the version under review.
    pub source: String,
    /// How close it is, in words.
    pub why: String,
    /// The higher the closer.
    pub likeness: f64,
}

/// Files and bytes of the change that are looked at.
const MOST_FILES: usize = 300;
const MOST_BYTES: usize = 8 * 1024 * 1024;
/// New functions and tables that are listed, the closest first.
const MOST_LISTED: usize = 30;

/// What stands before the list.
pub(crate) const ABOUT: &str = "candidates: new functions and tables, each with the closest ones there were";
/// Argus's own line about the list.
pub(crate) const NOTE: &str = "The candidates are no findings. Argus compared words and names, and there is always a \
closest one: most of them do something else. Where one seems to do the same, read both, and report it only when the \
new place can use the old one and they are meant to change together.\n";

/// The candidates of a change as text, or nothing. What fails here never keeps
/// a review from starting.
pub(crate) fn candidates(bench: &Bench) -> String {
    // Without a graph there is nothing to compare the change with.
    if bench.graph_root.is_none() {
        return String::new();
    }
    let Some(files) = changed_files(bench).ok().filter(|f| !f.is_empty()) else {
        return String::new();
    };
    let found = ask(bench, files).unwrap_or_default();
    // Many of them stand in one file.
    let read: RefCell<HashMap<String, Option<String>>> = RefCell::default();
    let text_of = |file: &str| {
        let mut read = read.borrow_mut();
        let text = read
            .entry(file.to_string())
            .or_insert_with(|| bench.repo.file_text(&bench.scope.head, file).ok().flatten());
        text.clone()
    };
    let (found, more) = there(found, text_of);
    listed(found, more, bench.page / 2)
}

fn changed_files(bench: &Bench) -> Result<Vec<ChangedFile>> {
    let (repo, scope) = (&bench.repo, &bench.scope);
    let mut files = Vec::new();
    let mut bytes = 0;
    for change in bench.changes.iter().take(MOST_FILES) {
        bench.cancel.check()?;
        let Some(file) = changed_file(repo, &scope.base, &scope.head, change)? else {
            continue;
        };
        bytes += file.text.len();
        if bytes > MOST_BYTES {
            break;
        }
        files.push(file);
    }
    Ok(files)
}

fn changed_file(repo: &Repo, base: &str, head: &str, change: &Change) -> Result<Option<ChangedFile>> {
    let Some(text) = repo.file_text(head, &change.path)? else {
        return Ok(None);
    };
    let before = change.old_path.as_deref().unwrap_or(&change.path);
    Ok(Some(ChangedFile {
        before: repo.file_text(base, before)?,
        path: change.path.clone(),
        text,
    }))
}

/// Asks the host; as with a graph tool, stopping the review does not wait for
/// the answer where the host allows that.
fn ask(bench: &Bench, files: Vec<ChangedFile>) -> Result<Vec<Nearby>> {
    let Some(root) = bench.graph_root.clone() else {
        return Ok(Vec::new());
    };
    let HostRef::Shared(host) = &bench.host else {
        return bench.host.get().nearby(&root, &files);
    };
    let (send, receive) = mpsc::channel();
    let host = host.clone();
    std::thread::spawn(move || {
        let _ = send.send(host.nearby(&root, &files));
    });
    loop {
        bench.cancel.check()?;
        match receive.recv_timeout(Duration::from_millis(20)) {
            Ok(answer) => return answer,
            Err(RecvTimeoutError::Timeout) => {}
            Err(RecvTimeoutError::Disconnected) => return Ok(Vec::new()),
        }
    }
}

/// An existing one with its line in the version under review.
struct Standing {
    line: usize,
    old: Existing,
}

/// Only what stands in the version under review too, word for word: the folder of
/// the graph can be at another one.
/// The closest come first, and no more are looked for than are listed: each file is read
/// through git. With them comes how many were not looked at.
fn there(mut found: Vec<Nearby>, text_of: impl Fn(&str) -> Option<String>) -> (Vec<(Nearby, Vec<Standing>)>, usize) {
    let closest = |new: &Nearby| new.near.iter().map(|old| old.likeness).fold(0.0, f64::max);
    found.sort_by(|a, b| closest(b).total_cmp(&closest(a)));
    let all = found.len();
    let mut looked_at = 0;
    let standing = |old: Existing| {
        let text = text_of(&old.file)?;
        let lines: Vec<&str> = text.lines().collect();
        let source: Vec<&str> = old.source.lines().collect();
        let at = lines
            .windows(source.len().max(1))
            .position(|w| w == source.as_slice())?;
        Some(Standing { line: at + 1, old })
    };
    let with_standing = found.into_iter().map(|mut new| {
        looked_at += 1;
        let near = std::mem::take(&mut new.near);
        (new, near.into_iter().filter_map(&standing).collect::<Vec<_>>())
    });
    let there = with_standing
        .filter(|(_, near)| !near.is_empty())
        .take(MOST_LISTED)
        .collect();
    (there, all - looked_at)
}

/// The list in at most `room` bytes.
fn listed(mut found: Vec<(Nearby, Vec<Standing>)>, more: usize, room: usize) -> String {
    let closest = |near: &[Standing]| near.iter().map(|s| s.old.likeness).fold(0.0, f64::max);
    found.sort_by(|(a, x), (b, y)| {
        let by_place = || (&a.file, a.line).cmp(&(&b.file, b.line));
        closest(y).total_cmp(&closest(x)).then_with(by_place)
    });
    let mut text = String::new();
    let mut shown = 0;
    for (new, near) in found.iter().take(MOST_LISTED) {
        let mut entry = format!(
            "new {} {} at {}:{}\n",
            new.what,
            one_line(&new.name, 120),
            new.file,
            new.line
        );
        for s in near {
            let (name, why) = (one_line(&s.old.name, 120), one_line(&s.old.why, 300));
            entry.push_str(&format!("  candidate: {name} at {}:{} ({why})\n", s.old.file, s.line));
        }
        if text.len() + entry.len() > room {
            break;
        }
        text.push_str(&entry);
        shown += 1;
    }
    if shown < found.len() + more {
        text.push_str(&format!("({} more are left out)\n", found.len() + more - shown));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::text::PAGE_BYTES;

    fn new(name: &str, likeness: f64) -> Nearby {
        Nearby {
            what: "function",
            name: name.to_string(),
            file: "shop/new.py".to_string(),
            line: 7,
            near: vec![Existing {
                name: format!("old_{name}"),
                file: "shop/old.py".to_string(),
                source: format!("def old_{name}():\n    pass"),
                why: "wording 0.50".to_string(),
                likeness,
            }],
        }
    }

    #[test]
    fn only_what_stands_in_the_version_is_a_candidate_and_the_closest_is_first() {
        let version = "import os\n\ndef old_a():\n    pass\n\ndef old_b():\n    pass\n\ndef old_c():\n    return 1\n";
        let found = there(vec![new("a", 0.4), new("b", 1.2), new("c", 2.0)], |file| {
            (file == "shop/old.py").then(|| version.to_string())
        });
        assert_eq!(
            listed(found.0, found.1, PAGE_BYTES / 2),
            "new function b at shop/new.py:7\n  candidate: old_b at shop/old.py:6 (wording 0.50)\n\
             new function a at shop/new.py:7\n  candidate: old_a at shop/old.py:3 (wording 0.50)\n"
        );
        let (none, more) = there(vec![new("a", 0.4)], |_| None);
        assert_eq!(listed(none, more, PAGE_BYTES / 2), "");
    }

    #[test]
    fn a_long_list_says_how_many_are_missing() {
        let many: Vec<Nearby> = (0..40).map(|_| new("a", 0.4)).collect();
        let (found, more) = there(many, |_| Some("def old_a():\n    pass\n".to_string()));
        let text = listed(found, more, PAGE_BYTES / 2);
        assert_eq!(text.matches("candidate:").count(), MOST_LISTED);
        assert!(text.ends_with("(10 more are left out)\n"), "{text}");
    }
}
