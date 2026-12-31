//! Lines of the files that have a name in them. Where the graph knows no user of a thing
//! they are the only sign of one: a template, a configuration, a name in a text.

use crate::{Server, MENTIONS_TIME};
use anyhow::Result;
use argus_core::inside::{is_file_inside, open_inside};
use argus_core::names::is_own_dir;
use argus_core::secrets::{leads_to_secret, looks_secret};
use argus_core::{kind, NodeLabel, NodeRec};
use argus_retrieve::names::clean_target;
use argus_retrieve::{is_constructor, is_document, is_property, lang_of, withhold, Impact, Later};
use std::collections::BTreeSet;
use std::io::Read;
use std::path::Path;
use std::time::Instant;

/// Shorter names are parts of everything.
const SHORTEST: usize = 4;
/// Names of one answer that are looked for.
const NAMES: usize = 3;
/// Lines that are shown for each.
const FEW: usize = 8;
/// In more lines than this a name is a word like any other.
const MANY: usize = 50;
/// Things of one name whose own lines are no uses.
const NAMESAKES: usize = 500;
/// A larger file is data, or a program wrote it. The largest source of a project is often
/// the one that calls the most.
const LARGEST: u64 = 2 * 1024 * 1024;

/// Lines with a name, as `path:line: text`.
pub(crate) struct Mentions {
    pub lines: Vec<String>,
    pub read: Looked,
}

/// How many of the files were looked through.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Looked {
    /// Not even all code: the time was up, there were lines enough, or one is too large.
    Part,
    /// All code, and not some large file that is none.
    AllCode,
    All,
}

impl Server {
    /// Lines of the repository's files that name `needle`, at most `most`, without those
    /// that `is_known` tells (by path and line). Texts up to [`LARGEST`] only, none that
    /// Argus wrote itself, and for at most [`MENTIONS_TIME`], so a large repository gives
    /// the lines found by then.
    pub(crate) fn mentions(&self, needle: &str, most: usize, mut is_known: impl FnMut(&str, i64) -> bool) -> Mentions {
        let started = Instant::now();
        let mut lines = Vec::new();
        let mut read = Looked::All;
        for rel in self.all_files(false).iter() {
            if started.elapsed() > MENTIONS_TIME {
                read = Looked::Part;
                break;
            }
            if rel.split('/').next().is_some_and(is_own_dir) {
                continue;
            }
            if self.for_others && looks_secret(rel) || !looks_secret(rel) && leads_to_secret(&self.root, rel) {
                // It can have the name: nobody may read that no file has it.
                read = read.min(Looked::AllCode);
                continue;
            }
            let text = match content_of(&self.root, rel) {
                Content::Text(text) if text.contains(needle) => text,
                Content::Text(_) | Content::NoText => continue,
                Content::NotRead => {
                    let is_code = lang_of(rel).is_some_and(|lang| !is_document(lang));
                    read = read.min(if is_code { Looked::Part } else { Looked::AllCode });
                    continue;
                }
            };
            let numbered = (1..).zip(text.lines());
            let found: Vec<i64> = numbered
                .filter(|(number, line)| has_word(line, needle) && !is_known(rel, *number))
                .map(|(number, _)| number)
                .take(most - lines.len())
                .collect();
            if found.is_empty() {
                continue;
            }
            let shown = withhold(rel, &text);
            for (number, line) in (1..).zip(shown.lines()).filter(|(number, _)| found.contains(number)) {
                let mut l: String = line.trim().chars().take(140).collect();
                if line.trim().chars().count() > 140 {
                    l.push('…');
                }
                lines.push(format!("{rel}:{number}: {l}"));
            }
            if lines.len() >= most {
                read = Looked::Part;
                break;
            }
        }
        Mentions { lines, read }
    }

    /// What is said where a change of `target` reaches nothing that the graph knows: which
    /// lines have its name. That no link is found is no proof that nothing uses it.
    pub(crate) fn without_users(&self, target: &str, found: &Impact) -> Result<String> {
        if !found.affected.is_empty() || !found.importers.is_empty() {
            return Ok(String::new());
        }
        let typed = clean_target(target);
        if let (None, Ok(rel)) = (&typed.symbol, self.resolve_file(&typed.text)) {
            return Ok(self.lines_that_name_a_file(&rel));
        }
        // What runs it, or may use it, is told already.
        let is_run = !found.endpoints.is_empty() || !found.queues.is_empty() || !found.dependent_services.is_empty();
        if is_run || !found.through_bases.callers.is_empty() || !found.same_name_places.is_empty() {
            return Ok(String::new());
        }
        let names: BTreeSet<(&str, bool)> = found.targets.iter().filter_map(name_to_look_for).collect();
        let mut out = String::new();
        for (name, is_made) in names.into_iter().take(NAMES) {
            out.push_str(&self.lines_that_name(name, is_made, found)?);
        }
        Ok(out)
    }

    /// A configuration, a Dockerfile, a document: a change can break what names it.
    fn lines_that_name_a_file(&self, rel: &str) -> String {
        let name = Path::new(rel).file_name().map(|n| n.to_string_lossy().to_string());
        let name = name.unwrap_or_else(|| rel.to_string());
        let lines = self.mentions(&name, 15, |file, _| file == rel).lines;
        match lines.len() {
            0 => String::new(),
            n => format!("Where `{name}` is named ({n} lines shown):\n{}", listed(&lines)),
        }
    }

    fn lines_that_name(&self, name: &str, is_made: bool, found: &Impact) -> Result<String> {
        let but = if found.tests.is_empty() { "" } else { " but tests" };
        let mut named = found.targets.iter().filter(|n| n.name == name);
        let known = match is_made {
            true => format!("The graph knows no call that makes a `{name}`{but}"),
            false if named.any(is_property) => {
                format!("`{name}` is a property, and the graph knows no reader of it{but}")
            }
            false => format!("The graph knows no user of `{name}`{but}"),
        };
        if name.starts_with("__") && name.ends_with("__") {
            return Ok(format!(
                "{known}. Python runs it itself, without a line that names it.\n"
            ));
        }
        if name.chars().count() < SHORTEST {
            return Ok(format!("{known}.\n"));
        }
        // Neither the lines of the thing itself are uses of it, nor the line that defines
        // another one of its name.
        let later = Later::read(self.store.as_ref())?;
        let targets = later.with(found.targets.clone());
        let namesakes = later.with(self.store.symbols_named(&[name.to_string()], NAMESAKES)?);
        let tests = self.tests_around(found)?;
        let mut defined: BTreeSet<(&str, i64)> = BTreeSet::new();
        let is_known = |file: &str, line: i64| {
            let is_in = |n: &&NodeRec| n.file_path == file && (n.start_line..=n.end_line).contains(&line);
            let is_around = |n: &&NodeRec| n.kind != kind::MODULE && is_in(n);
            let mut others = namesakes.iter().filter(is_around);
            tests.iter().any(|n| is_in(&n))
                || targets.iter().any(|n| is_around(&n))
                || others.any(|n| defined.insert((&n.id, n.start_line)))
        };
        let Mentions { lines, read } = self.mentions(name, MANY + 1, is_known);
        Ok(match lines.len() {
            0 => match read {
                Looked::All => format!("{known}, and no other line of the files has its name.\n"),
                Looked::AllCode => format!("{known}, and no other line of the code has its name.\n"),
                Looked::Part => {
                    format!("{known}. No other line with its name was found, but not all files were read.\n")
                }
            },
            n if n > MANY => format!("{known}, but more than {MANY} other lines have its name.\n"),
            n => {
                let first = if n > FEW {
                    format!(", the first {FEW}")
                } else {
                    String::new()
                };
                let lines = listed(&lines[..n.min(FEW)]);
                format!("{known}, but {n} other line(s) have its name{first}:\n{lines}")
            }
        })
    }

    /// All test code in the files of the tests that were found. A file of tests is such code as a
    /// whole. In Rust the tests stand in the file of what they test, whose other lines are code.
    fn tests_around(&self, found: &Impact) -> Result<Vec<NodeRec>> {
        let files: BTreeSet<&str> = found.tests.iter().map(|t| t.node.file_path.as_str()).collect();
        let mut tests = Vec::new();
        for file in files {
            tests.extend(self.store.symbols_of_file(file)?.into_iter().filter(|n| n.is_test));
        }
        Ok(tests)
    }
}

/// The name by which the source uses a thing, and true when that is the class whose
/// objects it makes. A file, a route and a service have none.
fn name_to_look_for(n: &NodeRec) -> Option<(&str, bool)> {
    match n.label {
        NodeLabel::Symbol if is_constructor(n) => Some((n.qualified_name.rsplit('.').nth(1)?, true)),
        NodeLabel::Symbol if matches!(n.kind.as_str(), kind::MODULE | kind::DOCUMENT | kind::SECTION) => None,
        NodeLabel::Symbol | NodeLabel::DbTable | NodeLabel::Queue => Some((&n.name, false)),
        _ => None,
    }
}

/// What is in a file, for a look at its lines.
enum Content {
    Text(String),
    /// A picture, an archive, or a file that is gone.
    NoText,
    /// A text that is too large, or that the system does not give.
    NotRead,
}

/// What a link leads to outside of `root` is none of its files.
fn content_of(root: &Path, path: &str) -> Content {
    match text_of(root, path) {
        Ok(content) => content,
        Err(_) if !is_file_inside(root, path) => Content::NoText,
        Err(_) => Content::NotRead,
    }
}

fn text_of(root: &Path, path: &str) -> std::io::Result<Content> {
    let mut file = open_inside(root, path)?;
    let mut bytes = Vec::new();
    // What is no text has a byte of zero near its start.
    file.by_ref().take(8 * 1024).read_to_end(&mut bytes)?;
    if bytes.contains(&0) {
        return Ok(Content::NoText);
    }
    if file.metadata()?.len() > LARGEST {
        return Ok(Content::NotRead);
    }
    file.read_to_end(&mut bytes)?;
    let text = String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned());
    Ok(Content::Text(text))
}

fn listed(lines: &[String]) -> String {
    lines.iter().map(|l| format!("- {l}\n")).collect()
}

/// True when `line` has this name and not only a longer one: `total` is not in `subtotal`.
fn has_word(line: &str, name: &str) -> bool {
    let is_part = |c: char| c.is_alphanumeric() || c == '_';
    line.match_indices(name).any(|(at, _)| {
        let before = line[..at].chars().next_back();
        let after = line[at + name.len()..].chars().next();
        !before.is_some_and(is_part) && !after.is_some_and(is_part)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_found_as_a_word() {
        for line in [
            "total(cart)",
            "x = \"total\"",
            "a.total",
            "{% total %}",
            "subtotal + total",
        ] {
            assert!(has_word(line, "total"), "{line}");
        }
        for line in ["subtotal", "total_due", "totals", "", "tota"] {
            assert!(!has_word(line, "total"), "{line}");
        }
        assert!(has_word("- ./compose.local.yaml", "compose.local.yaml"));
        assert!(has_word("größe = totalé, total", "total"));
    }

    #[test]
    fn a_large_text_is_told_apart_from_a_picture() {
        let dir = tempfile::tempdir().unwrap();
        let content = |bytes: &[u8]| {
            let path = dir.path().join("a");
            std::fs::write(&path, bytes).unwrap();
            match content_of(dir.path(), "a") {
                Content::Text(text) => format!("{} characters", text.chars().count()),
                Content::NoText => "no text".to_string(),
                Content::NotRead => "not read".to_string(),
            }
        };
        let large = vec![b'a'; 1024 * 1024];
        assert_eq!(content(&large), "1048576 characters");
        assert_eq!(content(&large.repeat(3)), "not read");
        // The marks of an old encoding do not hide the rest of a file.
        assert_eq!(content(b"caf\xe9 total"), "10 characters");
        assert_eq!(
            content(&[b"\x89PNG\r\n\x1a\n\0\0".as_slice(), &large.repeat(3)].concat()),
            "no text"
        );
        assert_eq!(content(b""), "0 characters");
        assert!(matches!(content_of(dir.path(), "gone"), Content::NoText));
    }
}
