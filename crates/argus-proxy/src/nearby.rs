//! For the Reviewer: what a folder had already that comes closest to what a
//! change adds, as it stands in the files of the folder.

use anyhow::Result;
use argus_agent::{ChangedFile, Existing, Nearby};
use argus_core::inside::read_inside;
use argus_mcp::{Nearest, Reader};
use argus_retrieve::same::{Candidate, NewFile, TableCandidate};
use argus_retrieve::withhold;
use std::path::Path;

pub(crate) const BEING_READ: &str =
    "The functions of this folder are being read. The first time after a start takes some seconds; ask again.";

/// Closest ones that are named for each new function or table.
const MOST: usize = 3;
/// A large folder is read for the first time in several waits of a question.
const TRIES: usize = 6;

type Opened = std::result::Result<Reader, (&'static str, String)>;

/// Nothing when the folder has no graph, or was not read in time.
pub(crate) fn nearby(open: impl Fn() -> Result<Opened>, files: &[ChangedFile]) -> Result<Vec<Nearby>> {
    let new = |f: &ChangedFile| NewFile {
        path: f.path.clone(),
        text: f.text.clone(),
        before: f.before.clone(),
    };
    let files: Vec<NewFile> = files.iter().map(new).collect();
    for _ in 0..TRIES {
        let Ok(reader) = open()? else { break };
        if let Some(found) = reader.nearest(&files, MOST)? {
            return Ok(told(reader.root(), found));
        }
    }
    Ok(Vec::new())
}

fn told(root: &Path, found: Nearest) -> Vec<Nearby> {
    let functions = found.functions.into_iter().map(|c| function(root, c));
    let tables = found.tables.into_iter().map(|c| table(root, c));
    functions.chain(tables).filter(|n| !n.near.is_empty()).collect()
}

/// Lines `from` to `to` of a file, as they are now, without the values that are not shown.
fn lines(root: &Path, file: &str, from: i64, to: i64) -> Option<String> {
    let text = String::from_utf8(read_inside(root, file).ok()?).ok()?;
    let text = withhold(file, &text);
    let (from, to) = (usize::try_from(from).ok()?.max(1), usize::try_from(to).ok()?);
    let lines: Vec<&str> = text
        .lines()
        .skip(from - 1)
        .take((to + 1).saturating_sub(from))
        .collect();
    (!lines.is_empty()).then(|| lines.join("\n"))
}

fn function(root: &Path, c: Candidate) -> Nearby {
    let near = c.near.into_iter().filter_map(|n| {
        let users = match n.used_by_files {
            0 => "no other file is known to use it".to_string(),
            1 => "used by 1 other file".to_string(),
            n => format!("used by {n} other files"),
        };
        Some(Existing {
            source: lines(root, &n.old.file_path, n.old.start_line, n.old.end_line)?,
            why: format!(
                "wording {:.2}, names and literals {:.2}, {users}",
                n.by_words, n.by_names
            ),
            name: n.old.qualified_name,
            file: n.old.file_path,
            likeness: n.by_words + n.by_names,
        })
    });
    Nearby {
        what: "function",
        near: near.collect(),
        name: c.new.qualified_name,
        file: c.new.file_path,
        line: c.new.start_line,
    }
}

fn table(root: &Path, c: TableCandidate) -> Nearby {
    let near = c.near.into_iter().filter_map(|(old, by_name, by_columns)| {
        let columns: Vec<&str> = old.columns.iter().map(|c| c.name.as_str()).collect();
        Some(Existing {
            source: lines(root, &old.place.file, old.place.line, old.place.line)?,
            why: format!(
                "name {by_name:.2}, columns {by_columns:.2}; it has {}",
                columns.join(", ")
            ),
            name: old.name.clone(),
            file: old.place.file.clone(),
            likeness: by_name + by_columns,
        })
    });
    Nearby {
        what: "table",
        near: near.collect(),
        name: c.new.name,
        file: c.new.place.file,
        line: c.new.place.line,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_are_those_of_the_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.py"), "one\ntwo\nthree\n").unwrap();
        assert_eq!(lines(dir.path(), "a.py", 2, 3).as_deref(), Some("two\nthree"));
        assert_eq!(lines(dir.path(), "a.py", 9, 9), None);
        assert_eq!(lines(dir.path(), "b.py", 1, 1), None);
    }
}
