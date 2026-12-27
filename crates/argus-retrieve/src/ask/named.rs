//! What the source and the graph say of a name besides the links to it. An evidence pack
//! tells it, because no link is no proof that nothing uses a thing.

use super::links::{family, is_code, is_common};
use super::source::{lines_with_each, word_at};
use super::{file_hashes, AskOptions, Asking, Row};
use crate::definitions::Lines;
use anyhow::Result;
use argus_core::{kind, NodeRec};
use argus_index::role::{self, Role};
use argus_store::GraphStore;
use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// Shorter names are words of everything.
const SHORTEST: usize = 4;
/// In more files than this nobody looks for a name: a pack must not wait.
const MOST_FILES: usize = 3000;
/// A name that more things have is a word of the project: a hundred migrations have their
/// `upgrade`, and no line with it tells which one it means.
const MOST_NAMESAKES: usize = 20;

/// A line of a file.
pub(crate) type Place = (String, i64);

/// What the text of the files says of a thing that nothing is known to use.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Named {
    /// It cannot tell: the name is too common to be followed, or there are too many files.
    Unknown,
    /// No other code has the name.
    Nowhere,
    /// What has the name is linked to something else that is called so.
    Elsewhere,
    /// A line of every file that names it without a link, the likeliest use first.
    At(Vec<Place>),
}

/// Reads names in the files and in the graph. Nothing here ends by the clock: the same
/// graph and the same files give the same answers on a busy machine too.
pub(crate) struct Names<'a> {
    store: &'a dyn GraphStore,
    opts: AskOptions,
    hashes: HashMap<String, String>,
    gone: HashSet<String>,
}

impl<'a> Names<'a> {
    pub(crate) fn new(store: &'a dyn GraphStore, root: Option<&Path>) -> Result<Names<'a>> {
        Ok(Names {
            store,
            opts: AskOptions {
                root: root.filter(|root| root.is_dir()).map(PathBuf::from),
                ..AskOptions::default()
            },
            hashes: file_hashes(store)?,
            gone: HashSet::new(),
        })
    }

    fn asking(&self) -> Asking<'_> {
        Asking::new(self.store, &self.opts, &self.hashes, &self.gone)
    }

    /// Whether there are calls that have the name of one of `of` and no known target: each
    /// may be a user that no link tells of. Those of `known`, by id, are told already.
    pub(crate) fn has_open_calls(&self, of: &[NodeRec], known: &HashSet<String>) -> Result<bool> {
        Ok(!self.asking().loose_calls(of, known, true)?.is_empty())
    }

    /// What the text says of each of `symbols`. `defined` has the lines where a symbol is
    /// defined once more: those do not name it, they are it.
    pub(crate) fn in_text(&self, symbols: &[&NodeRec], defined: &HashMap<String, Vec<Lines>>) -> Result<Vec<Named>> {
        let Some(root) = &self.opts.root else {
            return Ok(vec![Named::Unknown; symbols.len()]);
        };
        let asking = self.asking();
        let mut told = Vec::new();
        for x in symbols {
            told.push(self.can_be_told(&asking, x)?);
        }
        let mut out = vec![Named::Unknown; symbols.len()];
        // The files of one language are read once for all names.
        let mut families: Vec<&str> = symbols.iter().map(|x| family(&x.file_path)).collect();
        families.sort_unstable();
        families.dedup();
        for of in families {
            let these: Vec<usize> = (0..symbols.len())
                .filter(|at| told[*at] && family(&symbols[*at].file_path) == of)
                .collect();
            let Some(first) = these.first() else { continue };
            let mut words: Vec<&str> = these.iter().map(|at| symbols[*at].name.as_str()).collect();
            words.sort_unstable();
            words.dedup();
            let read = lines_with_each(root, &asking.code_like(symbols[*first]), &words);
            for at in these {
                let x = symbols[at];
                let read = words
                    .iter()
                    .position(|word| *word == x.name)
                    .and_then(|word| read.get(word));
                let Some(read) = read.filter(|read| read.complete) else {
                    continue;
                };
                let found = asking.not_linked(x, read.hits.clone(), None)?;
                if found.too_many > 0 {
                    continue;
                }
                let places = likeliest(x, found.rows, defined.get(&x.id).map_or(&[], Vec::as_slice));
                out[at] = match (places.is_empty(), found.elsewhere) {
                    (false, _) => Named::At(places),
                    (true, true) => Named::Elsewhere,
                    (true, false) if read.in_long_line => Named::Unknown,
                    (true, false) => Named::Nowhere,
                };
            }
        }
        Ok(out)
    }

    /// Whether the lines that have the name of `x` can tell anything of it.
    fn can_be_told(&self, asking: &Asking, x: &NodeRec) -> Result<bool> {
        if x.name.chars().count() < SHORTEST || is_common(&x.file_path, &x.name) {
            return Ok(false);
        }
        let own = family(&x.file_path);
        if asking.files.iter().filter(|f| is_code(f) && family(f) == own).count() > MOST_FILES {
            return Ok(false);
        }
        let namesakes = self
            .store
            .symbols_named(std::slice::from_ref(&x.name), MOST_NAMESAKES + 1)?;
        Ok(namesakes.len() <= MOST_NAMESAKES)
    }
}

/// One line of every file that these rows are in, the likeliest use of `x` first. What lies
/// near it comes before what is far away, and tests come last.
fn likeliest(x: &NodeRec, mut rows: Vec<Row>, defined: &[Lines]) -> Vec<Place> {
    let is_it =
        |row: &Row| row.path == x.file_path && defined.iter().any(|(from, to)| (*from..=*to).contains(&row.line));
    rows.retain(|row| !is_it(row));
    rows.sort_by_cached_key(|row| (row.path.clone(), !looks_used(x, &row.text), row.line));
    rows.dedup_by(|a, b| a.path == b.path);
    rows.sort_by_cached_key(|row| {
        let near = folders_in_common(&row.path, &x.file_path);
        (is_of_a_test(&row.path), !looks_used(x, &row.text), Reverse(near))
    });
    rows.into_iter().map(|row| (row.path, row.line)).collect()
}

/// Whether the name stands in the line as a use of `x` has it: that of a method behind an
/// object, that of a function in front of its arguments.
fn looks_used(x: &NodeRec, line: &str) -> bool {
    let Some(at) = word_at(line, &x.name) else { return false };
    match x.kind.as_str() {
        kind::METHOD => [".", "::", "->"].iter().any(|dot| line[..at].ends_with(dot)),
        _ => line[at + x.name.len()..].starts_with('('),
    }
}

/// Whether a file has tests or what they need.
pub(crate) fn is_of_a_test(path: &str) -> bool {
    matches!(role::of_path(path), Role::Test | Role::Fixture)
}

/// How many folders two paths start with together, and one more when they are the same file.
pub(crate) fn folders_in_common(a: &str, b: &str) -> usize {
    a.split('/').zip(b.split('/')).take_while(|(a, b)| a == b).count()
}
