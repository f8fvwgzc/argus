//! Code that is there already: functions whose body is, word for word or nearly,
//! that of another function of the repository.
//!
//! [`same_code`] compares the functions of some files with all others of their
//! language. What a function calls its own variables does not count; the names it
//! uses from outside and its literals do, and the rarer they are in the
//! repository the more. A pair that only looks alike is left out ([`Why`]).
//!
//! | Part | What it does |
//! |---|---|
//! | `function` | one function in numbers, read from the file on disk |
//! | `kept` | all functions of a repository, kept in memory |
//! | `numbers` | how alike two are, and the search for those that come close |
//! | `left_out`, `packages` | what is not compared and which pairs are not told |
//! | `differs` | what two functions do not have in common |
//! | `tables` | the same question for the tables of a change |
//! | `text` | the report for a person |
//!
//! This finds copies. A function that does the same in other words is not found.

mod differs;
mod function;
mod kept;
mod left_out;
mod numbers;
mod packages;
mod parallel;
mod tables;
#[cfg(test)]
mod tests;
mod text;

pub use differs::{what_differs, Difference, Differences};
pub(crate) use function::node_of;
pub use left_out::Why;

/// Whether a file by its place holds nothing to build on: a test, an example, a
/// generated or vendored file, a migration, something kept for old users.
pub(crate) fn is_left_out(path: &str) -> bool {
    left_out::place(path, b"").is_some()
}
pub use tables::{nearest_tables, TableCandidate};
pub use text::render;

use anyhow::{bail, Result};
use argus_core::inside::{is_file_inside, read_inside};
use argus_core::NodeRec;
use argus_index::wording::Reach;
use argus_store::GraphStore;
use function::{is_code, read_file, FileKept, Function};
use numbers::{Likeness, Placed, Search};
use packages::{Packages, Way};
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::Path;
use std::sync::Arc;
use std::time::Instant;

/// From this likeness on two functions are the same code, when their literals
/// are the same too. A pair that is not the same word for word never gets it.
const SAME: f64 = 0.95;
/// Nothing under it is told.
const NEARLY: f64 = 0.60;
/// The likeness of a pair that has every run of words in common and is not the
/// same all the same.
const NOT_QUITE: f64 = 0.94;

/// Two functions that are alike.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Same {
    /// The function of a file that was asked about. `service` is empty in both.
    pub new: NodeRec,
    pub old: NodeRec,
    pub likeness: f64,
    pub same_literals: bool,
    /// Files besides its own, tests left out, that surely use the old one.
    pub old_used_by_files: usize,
    /// More files that the graph says use it, by a name that it did not
    /// resolve for certain.
    #[serde(default)]
    pub old_perhaps_used_by_files: usize,
    /// The new place can use the old one as it is: it is public, in the same
    /// package, and needs no object of its own. That a module between the two is
    /// private is not seen.
    pub old_is_reachable: bool,
    /// Why not, as far as is known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub apart: Option<Apart>,
}

/// What stands between the new place and the old function.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Apart {
    /// It is private to its file, or to its folder and the new one is in another.
    OwnFile,
    OwnFolder,
    /// It is a method that needs an object of its class.
    NeedsObject,
    /// It is in a program of its own (`src/bin`, `main.rs`): nothing imports it.
    InProgram,
    /// It is in another package that the new one depends on. Whether that
    /// package hands it out is not known.
    OtherPackage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Level {
    /// Word for word, but for the names of variables.
    Same,
    Nearly,
}

impl Same {
    pub fn level(&self) -> Level {
        match self.likeness >= SAME && self.same_literals {
            true => Level::Same,
            false => Level::Nearly,
        }
    }
}

pub struct SameOptions {
    /// After this there is no answer.
    pub until: Instant,
    /// Pairs under this likeness are left out. Under 0.60 none is told anyway.
    pub at_least: f64,
}

/// Functions of `files` (paths relative to `root`) that repeat a function of
/// another file: for each the one that comes closest, best first. `None` when the
/// time was not enough; the first question about a repository reads all of it, and
/// what was read is kept for the next one.
pub fn same_code(
    store: &dyn GraphStore,
    root: &Path,
    files: &[String],
    opts: &SameOptions,
) -> Result<Option<Vec<Same>>> {
    Ok(look(store, root, files, opts)?.map(|found| found.pairs))
}

/// Which functions a person asks about.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Asked {
    /// Those of the files that differ from HEAD.
    Changed,
    /// Those of a file or a folder, relative to the repository.
    Under(String),
    All,
}

impl Asked {
    fn files(&self, store: &dyn GraphStore, root: &Path) -> Result<Vec<String>> {
        let mut files: Vec<String> = match self {
            Asked::Changed => argus_index::git::changed_files(root)?,
            Asked::All => store.file_hashes()?.into_keys().collect(),
            Asked::Under(path) => {
                let path = path.trim_start_matches("./").trim_end_matches('/');
                let inside = format!("{path}/");
                let everything = matches!(path, "" | ".");
                let known = store.file_hashes()?.into_keys();
                let mut files: Vec<String> = known
                    .filter(|f| everything || f == path || f.starts_with(&inside))
                    .collect();
                if files.is_empty() && is_file_inside(root, path) {
                    files.push(path.to_string());
                }
                if files.is_empty() {
                    bail!("the graph has no code in `{path}`");
                }
                files
            }
        };
        files.retain(|f| is_code(f) && root.join(f).is_file());
        files.sort();
        Ok(files)
    }
}

/// A pair with what differs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pair {
    #[serde(flatten)]
    pub same: Same,
    pub level: Level,
    #[serde(flatten)]
    pub differences: Differences,
}

/// What was compared, and what was found.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Report {
    pub pairs: Vec<Pair>,
    /// Files that were asked about, and their functions that were compared.
    pub files: usize,
    pub functions: usize,
    /// Functions of the repository they were compared with.
    pub compared_with: usize,
    /// Functions of those files with too few words, or that could not be read.
    pub too_small: usize,
    pub unread: usize,
    /// Functions of those files, and pairs, that were left out, by reason.
    pub left_out: BTreeMap<Why, usize>,
}

/// [`same_code`] for a person: also what differs, and what was left out and why.
/// `None` when the time was not enough.
pub fn report(store: &dyn GraphStore, root: &Path, asked: &Asked, until: Instant) -> Result<Option<Report>> {
    let files = asked.files(store, root)?;
    let opts = SameOptions {
        until,
        at_least: NEARLY,
    };
    let Some(found) = look(store, root, &files, &opts)? else {
        return Ok(None);
    };
    let differences = differs::all(root, &found.pairs);
    let pairs = found
        .pairs
        .into_iter()
        .zip(differences)
        .filter_map(|(same, differences)| {
            Some(Pair {
                level: same.level(),
                differences: differences?,
                same,
            })
        });
    Ok(Some(Report {
        pairs: pairs.collect(),
        ..found.report
    }))
}

/// The same two functions as they are on disk now, with the lines of today.
/// `None` when one is gone, or when they are no longer as alike as `same` says.
pub fn now(root: &Path, same: &Same) -> Option<Same> {
    let find = |node: &NodeRec| {
        let src = read_inside(root, &node.file_path).ok()?;
        let file = read_file(&node.file_path, &src);
        file.functions.into_iter().find(|f| f.node.id == node.id)
    };
    let (new, old) = (find(&same.new)?, find(&same.old)?);
    let as_alike = match same.level() {
        Level::Same => new.exact == old.exact,
        // How rare each word is was known only when they were compared.
        Level::Nearly => {
            let both = new.shape.iter().filter(|e| old.shape.binary_search(e).is_ok()).count();
            let either = new.shape.len() + old.shape.len() - both;
            new.exact != old.exact && both as f64 >= (NEARLY - 0.05) * either as f64
        }
    };
    as_alike.then(|| Same {
        new: new.node,
        old: old.node,
        ..same.clone()
    })
}

struct Found {
    pairs: Vec<Same>,
    report: Report,
}

fn look(store: &dyn GraphStore, root: &Path, files: &[String], opts: &SameOptions) -> Result<Option<Found>> {
    let mut read_again: Vec<String> = files.to_vec();
    // An old function may have changed since it was read. Then it is read again
    // and compared again. Who changes files all the time gets no answer.
    for _ in 0..3 {
        let Some(kept) = kept::files(store, root, &read_again, opts.until)? else {
            return Ok(None);
        };
        let judge = Judge::new(store, root, &kept);
        let Some(found) = judge.look(files, opts)? else {
            return Ok(None);
        };
        let hashes: HashMap<&str, &str> = kept.iter().map(|f| (f.path.as_str(), f.hash.as_str())).collect();
        let old: BTreeSet<&str> = found.pairs.iter().map(|p| p.old.file_path.as_str()).collect();
        let changed: Vec<String> = old
            .into_iter()
            .filter(|path| {
                let now = read_inside(root, path).map(|src| argus_core::content_hash(&src));
                now.ok().as_deref() != hashes.get(path).copied()
            })
            .map(str::to_string)
            .collect();
        if changed.is_empty() {
            return Ok(Some(found));
        }
        read_again.extend(changed);
    }
    Ok(None)
}

/// Decides which of the pairs that look alike are told.
struct Judge<'a> {
    store: &'a dyn GraphStore,
    files: &'a [Arc<FileKept>],
    packages: Packages<'a>,
    /// What each function surely uses, as name and the files that define it. Asked
    /// of the graph once.
    uses: RefCell<HashMap<String, HashMap<String, BTreeSet<String>>>>,
    users: RefCell<HashMap<String, (usize, usize)>>,
    /// The files that define a name, by language.
    defining: RefCell<HashMap<(&'static str, String), Vec<&'a str>>>,
}

/// Edges of one function that are looked at. One with more is used everywhere.
const MOST_EDGES: usize = 1000;
/// A name defined in more files than this says nothing of what is meant.
const MOST_DEFINITIONS: usize = 12;

impl<'a> Judge<'a> {
    fn new(store: &'a dyn GraphStore, root: &'a Path, files: &'a [Arc<FileKept>]) -> Judge<'a> {
        Judge {
            store,
            files,
            packages: Packages::new(root),
            uses: RefCell::default(),
            users: RefCell::default(),
            defining: RefCell::default(),
        }
    }

    fn look(&self, asked: &[String], opts: &SameOptions) -> Result<Option<Found>> {
        let asked: BTreeSet<&str> = asked.iter().map(String::as_str).collect();
        let is_new = |p: &Placed| asked.contains(p.file.path.as_str());
        let mut report = Report::default();
        for file in self.files.iter().filter(|f| asked.contains(f.path.as_str())) {
            report.files += 1;
            report.too_small += file.small;
            report.unread += file.unread;
            for (why, n) in &file.left_out {
                *report.left_out.entry(*why).or_default() += n;
            }
        }
        let mut pairs = Vec::new();
        for all in by_family(self.files).values() {
            let new: Vec<usize> = (0..all.len()).filter(|i| is_new(&all[*i])).collect();
            if new.is_empty() {
                continue;
            }
            report.functions += new.len();
            report.compared_with += all.len() - if new.len() == all.len() { 0 } else { new.len() };
            let search = Search {
                all,
                new: &new,
                until: opts.until,
            };
            let Some(found) = search.pairs() else { return Ok(None) };
            let mut left_out: HashMap<(usize, usize), Why> = HashMap::new();
            let mut told = Vec::new();
            for (a, b, likeness) in found {
                match self.why_not(&all[a], &all[b], all)? {
                    Some(why) => {
                        left_out.insert((a.min(b), a.max(b)), why);
                    }
                    None => told.push((a, b, likeness)),
                }
                if Instant::now() >= opts.until {
                    return Ok(None);
                }
            }
            // With both in the files that were asked about, one way round can do.
            left_out.retain(|pair, _| !told.iter().any(|(a, b, _)| *pair == (*a.min(b), *a.max(b))));
            for why in left_out.into_values() {
                *report.left_out.entry(why).or_default() += 1;
            }
            let told = told.into_iter().map(|(a, b, l)| self.same(&all[a], &all[b], l, all));
            pairs.extend(told.collect::<Result<Vec<_>>>()?);
        }
        pairs.retain(|p| p.likeness >= opts.at_least.max(NEARLY));
        let in_time = Instant::now() < opts.until;
        let pairs = best_of_each(pairs);
        Ok(in_time.then_some(Found { pairs, report }))
    }

    fn why_not(&self, new: &Placed, old: &Placed, all: &[Placed]) -> Result<Option<Why>> {
        let why = left_out::pair((new.file, new.function), (old.file, old.function));
        if why.is_some() {
            return Ok(why);
        }
        if self.way(new, old, all) == Way::None {
            return Ok(Some(Why::OtherPackage));
        }
        let names = new.function.bare_calls.intersection(&old.function.bare_calls);
        for name in names.filter(|n| **n != new.function.node.name && **n != old.function.node.name) {
            // What is defined once, or everywhere, cannot tell the two apart.
            let defining = self.defining(name, new.file.family);
            if !(2..=MOST_DEFINITIONS).contains(&defining.len()) {
                continue;
            }
            if self.meant(new, name, &defining)? != self.meant(old, name, &defining)? {
                return Ok(Some(Why::OtherCalls));
            }
        }
        Ok(None)
    }

    fn way(&self, new: &Placed, old: &Placed, all: &[Placed]) -> Way {
        let paths = all.iter().map(|p| p.file.path.as_str());
        self.packages
            .way(&new.file.path, &old.file.path, new.file.family, paths)
    }

    /// The files of a language that define `name`, at most one more than
    /// [`MOST_DEFINITIONS`].
    fn defining(&self, name: &str, family: &'static str) -> Vec<&'a str> {
        let mut known = self.defining.borrow_mut();
        let files = known.entry((family, name.to_string())).or_insert_with(|| {
            let files = self.files.iter();
            let defining = files.filter(|f| f.family == family && f.names.contains(name));
            defining.map(|f| f.path.as_str()).take(MOST_DEFINITIONS + 1).collect()
        });
        files.clone()
    }

    /// The files with the function that `name` can mean in `at`: what the graph has
    /// read from the source, else the own file, else the closest of those that
    /// define it.
    fn meant(&self, at: &Placed, name: &str, defining: &[&str]) -> Result<BTreeSet<String>> {
        let id = &at.function.node.id;
        if !self.uses.borrow().contains_key(id) {
            let mut used: HashMap<String, BTreeSet<String>> = HashMap::new();
            for (name, file) in self.store.used_by(id, MOST_EDGES)? {
                used.entry(name).or_default().insert(file);
            }
            self.uses.borrow_mut().insert(id.clone(), used);
        }
        if let Some(files) = self.uses.borrow()[id].get(name) {
            return Ok(files.clone());
        }
        if at.file.names.contains(name) {
            return Ok(BTreeSet::from([at.file.path.clone()]));
        }
        let in_common = |path: &str| {
            let both = path.split('/').zip(at.file.path.split('/'));
            both.take_while(|(a, b)| a == b).count()
        };
        let closest = defining.iter().min_by_key(|p| (Reverse(in_common(p)), p.len(), **p));
        Ok(closest.map(|p| p.to_string()).into_iter().collect())
    }

    fn same(&self, new: &Placed, old: &Placed, l: Likeness, all: &[Placed]) -> Result<Same> {
        let (n, o) = (new.function, old.function);
        let beside = |a: &str, b: &str| a.rsplit_once('/').map(|x| x.0) == b.rsplit_once('/').map(|x| x.0);
        let program_of_old = packages::program_of(&old.file.path, old.file.family);
        let apart = match o.reach {
            Reach::File => Some(Apart::OwnFile),
            Reach::Folder if !beside(&new.file.path, &old.file.path) => Some(Apart::OwnFolder),
            _ if o.needs_object => Some(Apart::NeedsObject),
            _ if program_of_old.is_some_and(|p| Some(p) != packages::program_of(&new.file.path, new.file.family)) => {
                Some(Apart::InProgram)
            }
            _ if self.way(new, old, all) != Way::SamePackage => Some(Apart::OtherPackage),
            _ => None,
        };
        let is_exact = n.exact == o.exact;
        let (sure, perhaps) = self.users(old)?;
        Ok(Same {
            new: n.node.clone(),
            old: o.node.clone(),
            likeness: if is_exact { 1.0 } else { l.shape.min(NOT_QUITE) },
            same_literals: n.literals == o.literals,
            old_used_by_files: sure,
            old_perhaps_used_by_files: perhaps,
            old_is_reachable: apart.is_none(),
            apart,
        })
    }

    /// The files besides its own, tests left out, that surely use `f`, and how
    /// many more the graph has a use by its name alone in.
    fn users(&self, f: &Placed) -> Result<(usize, usize)> {
        let id = &f.function.node.id;
        if let Some(known) = self.users.borrow().get(id) {
            return Ok(*known);
        }
        let files = |users: Vec<(String, bool)>| -> BTreeSet<String> {
            let others = users.into_iter().filter(|(file, test)| !test && *file != f.file.path);
            others.map(|(file, _)| file).collect()
        };
        let sure = files(self.store.users_of(id, MOST_EDGES)?);
        let perhaps = files(self.store.guessed_users_of(id, MOST_EDGES)?);
        let count = (sure.len(), perhaps.difference(&sure).count());
        self.users.borrow_mut().insert(id.clone(), count);
        Ok(count)
    }
}

/// The functions by language, in the order of their files.
fn by_family(files: &[Arc<FileKept>]) -> BTreeMap<&'static str, Vec<Placed<'_>>> {
    let mut all: BTreeMap<&'static str, Vec<Placed>> = BTreeMap::new();
    for file in files {
        let placed = file.functions.iter().map(|function| Placed { file, function });
        all.entry(file.family).or_default().extend(placed);
    }
    all
}

/// The closest old function of each new one, once for each pair: of two that are
/// both new, the one that can stay is the old one. Best first.
fn best_of_each(mut pairs: Vec<Same>) -> Vec<Same> {
    let place = |n: &NodeRec| (n.file_path.clone(), n.start_line, n.id.clone());
    pairs.sort_by(|a, b| {
        let rest = |s: &Same| {
            (
                Reverse(s.old_is_reachable),
                Reverse(s.old_used_by_files),
                place(&s.old),
                place(&s.new),
            )
        };
        b.likeness.total_cmp(&a.likeness).then_with(|| rest(a).cmp(&rest(b)))
    });
    let mut has_one = BTreeSet::new();
    let mut seen = BTreeSet::new();
    pairs.retain(|p| {
        let ids = [
            p.new.id.clone().min(p.old.id.clone()),
            p.new.id.clone().max(p.old.id.clone()),
        ];
        !has_one.contains(&p.new.id) && seen.insert(ids) && has_one.insert(p.new.id.clone())
    });
    pairs
}

/// A file of a version that need not be on disk.
pub struct NewFile {
    pub path: String,
    pub text: String,
    /// The file before the change; `None` for a file that was not there.
    pub before: Option<String>,
}

/// A function that comes close to a new one, however far that is.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Near {
    pub old: NodeRec,
    /// How alike the two are by their runs of words, and by the names and literals
    /// they use, each 0 to 1.
    pub by_words: f64,
    pub by_names: f64,
    pub used_by_files: usize,
}

/// A function that `files` add, with the old functions that come closest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    pub new: NodeRec,
    pub near: Vec<Near>,
}

/// Candidates for somebody who can judge: for each function that `files` add, the
/// `most` closest functions of other files as they are on disk under `root`. That
/// one is close says nothing: there is always a closest one.
pub fn nearest(
    store: &dyn GraphStore,
    root: &Path,
    files: &[NewFile],
    most: usize,
    until: Instant,
) -> Result<Option<Vec<Candidate>>> {
    let Some(mut kept) = kept::files(store, root, &[], until)? else {
        return Ok(None);
    };
    let mut added: BTreeSet<String> = BTreeSet::new();
    kept.retain(|f| !files.iter().any(|n| n.path == f.path));
    for file in files.iter().filter(|f| is_code(&f.path)) {
        let before = file.before.as_deref().unwrap_or("");
        let before = read_file(&file.path, before.as_bytes());
        let now = read_file(&file.path, file.text.as_bytes());
        let was_there = |f: &Function| before.functions.iter().any(|b| b.node.id == f.node.id);
        added.extend(
            now.functions
                .iter()
                .filter(|f| !was_there(f))
                .map(|f| f.node.id.clone()),
        );
        kept.push(Arc::new(now));
    }
    kept.sort_by(|a, b| a.path.cmp(&b.path));
    let judge = Judge::new(store, root, &kept);
    let mut candidates = Vec::new();
    for all in by_family(&kept).values() {
        let new: Vec<usize> = (0..all.len())
            .filter(|i| added.contains(&all[*i].function.node.id))
            .collect();
        let search = Search { all, new: &new, until };
        // Some of them will be left out.
        let Some(found) = search.nearest(8 * most) else {
            return Ok(None);
        };
        for (a, others) in found {
            let mut near = Vec::new();
            for (b, l) in others {
                let is_added = added.contains(&all[b].function.node.id);
                if near.len() < most && !is_added && judge.why_not(&all[a], &all[b], all)?.is_none() {
                    near.push(Near {
                        old: all[b].function.node.clone(),
                        by_words: l.shape,
                        by_names: l.content,
                        used_by_files: judge.users(&all[b])?.0,
                    });
                }
            }
            let new = all[a].function.node.clone();
            candidates.push(Candidate { new, near });
        }
    }
    Ok(Some(candidates))
}
