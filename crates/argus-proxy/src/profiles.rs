//! Recorded profiles (flame graphs) a person gave to Argus: what is kept of
//! them, what a page draws, and what Codex is told when a request is about speed.
//!
//! A profile belongs to a project: the folder its main checkout has. It is
//! kept in the usage store as two records, so that what a conversation needs is
//! small: [`KIND`] with the functions and their shares, and [`TREE`] with the
//! calls for the flame graph. The first ones are in memory while the daemon
//! runs, so no request waits for the database.
//!
//! No record holds an absolute path, an address, an argument, an environment
//! variable or the name of a computer: what a profiler wrote about the machine is
//! not taken over, and every name goes through [`without_folders`].

use crate::notes::Trial;
use crate::session::{Graph, ProfileNotes};
use anyhow::{anyhow, bail, ensure, Context, Result};
use argus_core::{content_hash, stable_id, AppRecord, SymbolRec};
use argus_profile::{
    block_or_reason, layout, read_with_symbols, text_hashes, Frame, Mapped, Node, Place, Profile, Rect, Silence,
    MAX_BYTES, OTHER,
};
use argus_retrieve::budget::count;
use argus_store::{GraphStore, Store};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// Records of the functions and their shares.
pub const KIND: &str = "profile";
/// Records of the calls, under the same ids.
pub const TREE: &str = "profile_tree";
/// Profiles kept per project, by the time they were imported.
pub const KEPT: usize = 20;
/// Bytes of the two records of a profile together at most.
pub const MAX_STORED: usize = 2_000_000;
/// Functions kept per profile, heaviest first. In a profile of so many
/// functions the last ones hold next to nothing.
const MOST_SYMBOLS: usize = 300;
/// Lines, callers and library functions kept per function.
const MOST_SHARES: usize = 20;
/// Characters of a line of source or a name that are kept.
const LONGEST_NAME: usize = 300;
/// Names kept of the way to the first function: a recursion can make it thousands long.
const LONGEST_WAY: usize = 64;
/// Rectangles a page gets at most.
pub const MOST_BOXES: usize = 4_000;
/// Tokens of the text for Codex at most.
pub const MOST_TOKENS: usize = 400;
/// A profile older than this is not sent: the code and what it runs on have moved on.
const MOST_DAYS: i64 = 30;
const DAY: i64 = 86_400_000;
/// How long a request may wait for what a profile says.
pub const PROFILE_TIME: Duration = Duration::from_millis(50);

/// A kept profile without its calls.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Kept {
    pub id: String,
    /// The name of the file it was read from.
    pub file: String,
    /// What wrote it, for a person ([`argus_profile::Format::label`]).
    pub format: String,
    /// Milliseconds since 1970.
    pub imported_at: i64,
    /// What was left out, each a sentence for a person.
    pub notes: Vec<String>,
    /// As it was when it was imported. Compare a copy with the code of today.
    pub mapped: Mapped,
}

/// The calls of a profile, as small as they can be written.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Tree {
    functions: Vec<Function>,
    /// Function, caller and own weight. Callers stand first, and the first call
    /// is the root and its own caller.
    calls: Vec<(u32, u32, f64)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
struct Function {
    name: String,
    place: Place,
    /// Path in the project and first line, for the project's own code.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    line: Option<u32>,
    /// Index in the symbols of [`Kept::mapped`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    symbol: Option<u32>,
}

/// What a profile says about the code as it is now.
#[derive(Debug, Clone, PartialEq)]
pub struct Measured {
    pub id: String,
    pub text: String,
    /// The files the text names.
    pub files: Vec<String>,
}

/// Why nothing is said. Shown, it is a sentence for a person.
#[derive(Debug, Clone, PartialEq)]
pub enum Why {
    NoProfile,
    /// The code cannot be read now, and why.
    NoGraph(String),
    /// Recorded this many days ago.
    TooOld(i64),
    /// The reads took longer than a request may wait.
    Slow,
    Failed(String),
    Says(Silence),
}

impl Why {
    /// A short name that stays the same, to count the reasons by.
    pub fn key(&self) -> &'static str {
        match self {
            Why::NoProfile => "no_profile",
            Why::NoGraph(_) => "no_graph",
            Why::TooOld(_) => "too_old",
            Why::Slow => "slow",
            Why::Failed(_) => "failed",
            Why::Says(silence) => silence.key(),
        }
    }
}

impl fmt::Display for Why {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Why::NoProfile => f.write_str("There is no profile of this folder."),
            Why::NoGraph(why) => f.write_str(why),
            Why::TooOld(days) => write!(
                f,
                "The profile was recorded more than {days} days ago; one older than {MOST_DAYS} days is not used."
            ),
            Why::Slow => f.write_str("Reading the code the profile names took too long."),
            Why::Failed(error) => write!(f, "The code graph could not be read: {error}"),
            Why::Says(silence) => silence.fmt(f),
        }
    }
}

/// The profiles a conversation may use.
#[derive(Debug, Clone)]
pub struct Shelf {
    /// Newest recording first.
    pub kept: Arc<Vec<Kept>>,
    /// Milliseconds since 1970.
    pub now: i64,
    /// How long the reads may take together.
    pub time: Duration,
}

impl Default for Shelf {
    fn default() -> Self {
        Shelf {
            kept: Arc::default(),
            now: 0,
            time: PROFILE_TIME,
        }
    }
}

impl Shelf {
    /// What the newest profile that still holds says, or why the newest says nothing.
    pub fn measured(&self, graph: &Graph) -> Result<Measured, Why> {
        let until = Instant::now() + self.time;
        let mut newest = None;
        for kept in self.kept.iter() {
            // Whoever asks looks at the time of the first one; more are not begun.
            if newest.is_some() && Instant::now() >= until {
                return Err(Why::Slow);
            }
            match kept.measured(graph.store, graph.root, self.now) {
                Ok(measured) => return Ok(measured),
                Err(why) => {
                    newest.get_or_insert(why);
                }
            }
        }
        Err(newest.unwrap_or(Why::NoProfile))
    }
}

impl Kept {
    /// When it was recorded, as far as known.
    pub fn recorded_at(&self) -> i64 {
        self.mapped.recorded_at.unwrap_or(self.imported_at)
    }

    /// The functions compared with the code of today.
    fn today(&self, store: &dyn GraphStore, root: &Path) -> Result<Mapped> {
        let inlined = self.mapped.symbols.iter().filter_map(|s| s.inlined.as_ref());
        let ids: BTreeSet<&String> = self
            .mapped
            .symbols
            .iter()
            .map(|s| &s.id)
            .chain(inlined.map(|i| &i.id))
            .collect();
        let ids: Vec<String> = ids.into_iter().cloned().collect();
        let symbols: Vec<SymbolRec> = store
            .nodes(&ids)?
            .into_iter()
            .map(|n| SymbolRec {
                id: n.id,
                kind: n.kind,
                file_path: n.file_path,
                start_line: n.start_line,
                end_line: n.end_line,
                ..SymbolRec::default()
            })
            .collect();
        let mut mapped = self.mapped.clone();
        mapped.compare(&symbols, text_hashes(root));
        Ok(mapped)
    }

    /// What Codex would be told: the same text in a conversation and for a person who asks.
    pub fn measured(&self, store: &dyn GraphStore, root: &Path, now: i64) -> Result<Measured, Why> {
        let age = now - self.recorded_at();
        if age > MOST_DAYS * DAY {
            return Err(Why::TooOld(age / DAY));
        }
        let mapped = self.today(store, root).map_err(|e| Why::Failed(format!("{e:#}")))?;
        let text = block_or_reason(&mapped, MOST_TOKENS).map_err(Why::Says)?;
        let files: BTreeSet<&String> = mapped
            .symbols
            .iter()
            .map(|s| &s.path)
            .filter(|path| crate::session::mentions(&text, path))
            .collect();
        Ok(Measured {
            id: self.id.clone(),
            files: files.into_iter().cloned().collect(),
            text,
        })
    }

    /// What a list shows of it.
    pub fn head(&self) -> Value {
        let m = &self.mapped;
        json!({
            "id": self.id,
            "title": m.title,
            "file": self.file,
            "format": self.format,
            "recorded_at": m.recorded_at,
            "time_of_file": m.time_of_file,
            "imported_at": self.imported_at,
            "samples": m.samples,
            "sampled": m.sampled,
            "unit": m.unit,
            "measure": m.measure,
            "total": m.total,
            "own_share": if m.total > 0.0 { m.own / m.total } else { 0.0 },
            "tied_share": m.mapped_share(),
            "notes": self.notes,
        })
    }
}

/// The text of a profile for a person or a page, and its size, or why there is none.
pub fn hot(kept: Option<&Kept>, said: &Result<Measured, Why>) -> Value {
    let (text, reason) = match said {
        Ok(measured) => (Some(&measured.text), None),
        Err(why) => (None, Some(why)),
    };
    json!({
        "id": kept.map(|k| &k.id),
        "title": kept.map(|k| &k.mapped.title),
        "text": text,
        "tokens": text.map_or(0, |t| count(t)),
        "reason": reason.map(Why::to_string),
        "reason_key": reason.map(Why::key),
    })
}

/// The reasons for silence as the page and the report name them.
const REASONS: [(&str, &str); 16] = [
    ("no_profile", "no profile of the folder"),
    ("too_old", "recorded more than 30 days ago"),
    ("few_samples", "fewer than 200 samples"),
    ("changed", "the measured code has changed"),
    ("written_since", "the files were written after the recording"),
    ("said_before", "said earlier in the conversation"),
    ("no_own_code", "no sample in the folder's own code"),
    ("no_names", "functions without names"),
    ("not_tied", "functions that could not be found"),
    ("all_small", "no function with 3% of the time"),
    ("too_long", "more than 400 tokens"),
    ("no_room", "no room left for packs"),
    ("limit", "no more packs in the conversation"),
    ("slow", "not read in time"),
    ("failed", "the code graph could not be read"),
    ("no_graph", "no code graph"),
];

/// The counters in words, for the page and the report: what happened, and why
/// nothing was said to the rest.
pub fn in_words(notes: &ProfileNotes, mode: Trial, packs: bool) -> (String, String) {
    let each = |tokens: u64, n: u64| tokens.checked_div(n).unwrap_or(0);
    let messages = match notes.asked {
        1 => "1 message about speed".to_string(),
        n => format!("{n} messages about speed"),
    };
    let would = format!(
        "{} of {messages} would have got a text of {} tokens on average",
        notes.would_add,
        each(notes.tokens_would_add, notes.would_add)
    );
    let sent = format!(
        "{} of {messages} got a text of {} tokens on average",
        notes.added,
        each(notes.tokens, notes.added)
    );
    let head = match (mode, notes.asked) {
        (Trial::Off, _) => "Off: nothing is worked out.".to_string(),
        _ if !packs => "Not sent: \"Add graph context\" is off.".to_string(),
        (_, 0) => "No message about speed yet.".to_string(),
        _ => match (notes.added, notes.would_add) {
            (0, _) => format!("{would}. Nothing was sent."),
            (_, 0) => format!("{sent}."),
            _ => format!("{sent}; {would}."),
        },
    };
    if notes.asked == 0 {
        return (head, String::new());
    }
    let mut silent: Vec<(&String, &u64)> = notes.silent.iter().collect();
    silent.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    let word = |key: &str| {
        REASONS
            .iter()
            .find(|(k, _)| *k == key)
            .map_or(key.to_string(), |(_, w)| w.to_string())
    };
    let silent: Vec<String> = silent.iter().map(|(key, n)| format!("{} {n}", word(key))).collect();
    let milliseconds = |micro: u64| format!("{:.1} ms", micro as f64 / 1000.0);
    let mut detail = format!(
        "Reading took {} on average, {} at most.",
        milliseconds(each(notes.microseconds, notes.asked)),
        milliseconds(notes.slowest_microseconds)
    );
    if !silent.is_empty() {
        detail = format!("Nothing to say to the others: {}. {detail}", silent.join(", "));
    }
    (head, detail)
}

/// What an import is made from.
pub struct Import<'a> {
    pub file: &'a Path,
    pub title: Option<&'a str>,
    /// The folder whose graph the functions are tied to.
    pub root: &'a Path,
    /// As the graph of the folder was indexed ([`argus_index::scan`]).
    pub service_depth: usize,
    /// Milliseconds since 1970.
    pub now: i64,
}

/// The kept profiles by project.
pub struct Profiles {
    /// Newest recording first.
    kept: Mutex<BTreeMap<String, Arc<Vec<Kept>>>>,
    /// Held while records are written, so that two imports do not both count to twenty.
    writing: Mutex<()>,
}

impl Profiles {
    /// Reads what is kept. A record this version cannot read is left where it is.
    pub fn open(store: &Store) -> Profiles {
        let records = store.list_records(KIND, "", i64::MIN).unwrap_or_else(|e| {
            eprintln!("argus: the profiles could not be read: {e:#}");
            Vec::new()
        });
        let mut kept: BTreeMap<String, Vec<Kept>> = BTreeMap::new();
        for record in records {
            match serde_json::from_str(&record.data) {
                Ok(profile) => kept.entry(record.owner).or_default().push(profile),
                Err(e) => eprintln!("argus: the profile {} could not be read: {e}", record.id),
            }
        }
        if !kept.is_empty() {
            // The first count of tokens loads their table, which takes longer
            // than a request may wait for a profile.
            std::thread::spawn(|| count(""));
        }
        let kept = kept
            .into_iter()
            .map(|(owner, list)| (owner, Arc::new(newest_first(list))));
        Profiles {
            kept: Mutex::new(kept.collect()),
            writing: Mutex::new(()),
        }
    }

    /// The profiles of a project, newest recording first.
    pub fn of(&self, owner: &str) -> Arc<Vec<Kept>> {
        lock(&self.kept).get(owner).cloned().unwrap_or_default()
    }

    /// Every project with its profiles.
    pub fn all(&self) -> BTreeMap<String, Arc<Vec<Kept>>> {
        lock(&self.kept).clone()
    }

    /// The profile `id` and the project it belongs to.
    pub fn find(&self, id: &str) -> Result<(String, Kept)> {
        let kept = lock(&self.kept);
        let mut all = kept
            .iter()
            .flat_map(|(owner, list)| list.iter().map(move |k| (owner, k)));
        all.find(|(_, k)| k.id == id)
            .map(|(owner, k)| (owner.clone(), k.clone()))
            .ok_or_else(|| anyhow!("there is no profile {id}"))
    }

    /// Reads a file and keeps what it holds for the project `owner`. Returns the
    /// profile and how many older ones gave way. The same file again takes the
    /// place of the first.
    pub fn import(&self, store: &Store, owner: &str, from: &Import) -> Result<(Kept, usize)> {
        let (mut kept, tree) = read_file(owner, from)?;
        let _writing = lock(&self.writing);
        // Two imports in one millisecond still have an order.
        let newest = self.of(owner).iter().map(|k| k.imported_at).max();
        kept.imported_at = newest.map_or(from.now, |n| from.now.max(n + 1));
        let records = records(owner, &mut kept, tree)?;
        store.put_records(&records)?;
        let mut list: Vec<Kept> = self.of(owner).iter().filter(|k| k.id != kept.id).cloned().collect();
        list.push(kept.clone());
        list.sort_by_key(|k| -k.imported_at);
        let old = list.split_off(list.len().min(KEPT));
        for profile in &old {
            delete_records(store, &profile.id)?;
        }
        lock(&self.kept).insert(owner.to_string(), Arc::new(newest_first(list)));
        Ok((kept, old.len()))
    }

    /// Deletes a profile. False when there is none with this id.
    pub fn delete(&self, store: &Store, id: &str) -> Result<bool> {
        let _writing = lock(&self.writing);
        let Ok((owner, _)) = self.find(id) else {
            return Ok(false);
        };
        delete_records(store, id)?;
        let left = self.of(&owner).iter().filter(|k| k.id != id).cloned().collect();
        lock(&self.kept).insert(owner, Arc::new(left));
        Ok(true)
    }

    /// The flame graph of a profile for a page `width` wide. With the graph and
    /// the folder of the code the functions are compared with what they are now.
    pub fn picture(&self, store: &Store, kept: &Kept, width: f64, code: Option<&Graph>) -> Result<Value> {
        let (tree, mapped) = stored(store, kept, code)?;
        let boxes = boxes(&tree.profile(kept), width);
        // Only the functions that are drawn.
        let mut place: HashMap<u32, usize> = HashMap::new();
        let mut functions: Vec<&Function> = Vec::new();
        for b in &boxes {
            place.entry(b.frame).or_insert_with(|| {
                functions.push(&tree.functions[b.frame as usize]);
                functions.len() - 1
            });
        }
        let round = |x: f64| (x * 100.0).round() / 100.0;
        let boxes: Vec<Value> = boxes
            .iter()
            .map(|b| {
                json!({
                    "function": place[&b.frame],
                    "parent": b.parent,
                    "depth": b.depth,
                    "x": round(b.x),
                    "width": round(b.width),
                    "own": b.own,
                    "total": b.total,
                    "left_out": b.left_out,
                })
            })
            .collect();
        Ok(json!({
            "profile": kept.head(),
            "width": width,
            "compared": code.is_some(),
            "functions": functions,
            "boxes": boxes,
            "symbols": mapped.symbols,
        }))
    }

    /// Every kept call, for a page that lays them out itself: who zooms into a
    /// call sees what [`MOST_BOXES`] leaves out of the whole. A call is its
    /// function, its caller and its own weight; callers stand first, and the
    /// first one is the root and its own caller.
    pub fn calls(&self, store: &Store, kept: &Kept, code: Option<&Graph>) -> Result<Value> {
        let (tree, mapped) = stored(store, kept, code)?;
        Ok(json!({
            "profile": kept.head(),
            "compared": code.is_some(),
            "functions": tree.functions,
            "calls": tree.calls,
            "symbols": mapped.symbols,
        }))
    }
}

/// The calls of a profile, and its functions: compared with the code of today
/// when that is given, else as they were recorded.
fn stored(store: &Store, kept: &Kept, code: Option<&Graph>) -> Result<(Tree, Mapped)> {
    let record = store
        .get_record(TREE, &kept.id)?
        .ok_or_else(|| anyhow!("the calls of this profile are not stored"))?;
    let tree = serde_json::from_str(&record.data).context("the calls of this profile cannot be read")?;
    let mapped = match code {
        Some(graph) => kept.today(graph.store, graph.root)?,
        None => kept.mapped.clone(),
    };
    Ok((tree, mapped))
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

fn newest_first(mut list: Vec<Kept>) -> Vec<Kept> {
    list.sort_by(|a, b| {
        let time = |k: &Kept| (k.recorded_at(), k.imported_at);
        time(b).cmp(&time(a)).then_with(|| a.id.cmp(&b.id))
    });
    list
}

fn delete_records(store: &Store, id: &str) -> Result<()> {
    // The small one last: while it is there the profile is listed and can be deleted again.
    store.delete_record(TREE, id)?;
    store.delete_record(KIND, id)
}

/// The folder a project is known by: the main checkout of the repository
/// `folder` is in, or outside of git the folder itself. The same as the `root` of
/// the projects, without a call of git: a request may ask for it.
pub fn project_folder(folder: &Path) -> PathBuf {
    let checkout = folder.ancestors().find(|dir| argus_index::is_checkout(dir));
    checkout.map_or_else(|| folder.to_path_buf(), argus_index::main_checkout)
}

/// At most [`MAX_BYTES`] of a regular file.
fn read_limited(file: &Path) -> Result<Vec<u8>> {
    let about = || format!("cannot read {}", file.display());
    // Asked before it is opened: to open a pipe would wait for a writer.
    ensure!(
        std::fs::metadata(file).with_context(about)?.is_file(),
        "{} is not a file",
        file.display()
    );
    let mut bytes = Vec::new();
    let limit = MAX_BYTES as u64 + 1;
    std::fs::File::open(file)
        .and_then(|f| f.take(limit).read_to_end(&mut bytes))
        .with_context(about)?;
    ensure!(
        bytes.len() <= MAX_BYTES,
        "{} is larger than {} MB. Record a shorter time.",
        file.display(),
        MAX_BYTES >> 20
    );
    Ok(bytes)
}

/// The file samply writes beside a recording, with the names of its functions.
fn symbols_beside(file: &Path) -> Option<Vec<u8>> {
    let name = file.file_name()?.to_str()?;
    let name = name.strip_suffix(".gz").unwrap_or(name);
    let stem = name.strip_suffix(".json").unwrap_or(name);
    [format!("{name}.syms.json"), format!("{stem}.syms.json")]
        .iter()
        .find_map(|beside| read_limited(&file.with_file_name(beside)).ok())
}

fn read_file(owner: &str, from: &Import) -> Result<(Kept, Tree)> {
    let bytes = read_limited(from.file)?;
    let mut profile = read_with_symbols(&bytes, symbols_beside(from.file).as_deref())?;
    let mut notes = std::mem::take(&mut profile.notes);
    // A time to come is a clock that was wrong.
    profile.recorded_at = profile.recorded_at.filter(|at| (1..=from.now).contains(at));
    let time_of_file = profile.recorded_at.is_none();
    if time_of_file {
        let written = std::fs::metadata(from.file).and_then(|m| m.modified()).ok();
        let written = written.and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
        let written = written.and_then(|t| i64::try_from(t.as_millis()).ok());
        profile.recorded_at = Some(written.unwrap_or(from.now).min(from.now));
        notes
            .push("The profile does not say when it was recorded; the time its file was last written is taken.".into());
    }
    let files = argus_index::scan(from.root, from.service_depth)?;
    let symbols: Vec<SymbolRec> = argus_index::parse_many(&files)
        .into_iter()
        .filter_map(|(_, parsed)| parsed.ok())
        .flat_map(|parsed| parsed.symbols)
        .collect();
    let mut mapped = argus_profile::map(&profile, &symbols, from.root);
    if mapped.recorded_root.take().is_some() {
        notes.push("It was recorded in another folder; its files were found by their paths inside that one.".into());
    }
    let name = from.file.file_name().unwrap_or_default().to_string_lossy();
    // The name a profiler gives can be the whole command line.
    mapped.title = match from.title.map(str::trim).filter(|t| !t.is_empty()) {
        Some(title) => clean(title),
        None => clean(name.split('.').next().filter(|stem| !stem.is_empty()).unwrap_or(&name)),
    };
    mapped.measure = clean(&mapped.measure);
    mapped.time_of_file = time_of_file;
    let tree = Tree::of(&profile, &mapped);
    let kept = Kept {
        id: stable_id(&["profile", owner, &content_hash(&bytes)]),
        file: clean(&name),
        format: profile.format.label().to_string(),
        imported_at: from.now,
        notes: notes.iter().map(|n| without_folders(n)).collect(),
        mapped: trimmed(mapped),
    };
    Ok((kept, tree))
}

/// What is stored of the functions: the heaviest, with the heaviest of their
/// lines, callers and library functions. The text for Codex stays the same.
fn trimmed(mut mapped: Mapped) -> Mapped {
    mapped.frames.clear();
    mapped.symbols.truncate(MOST_SYMBOLS);
    for symbol in &mut mapped.symbols {
        symbol.lines.truncate(MOST_SHARES);
        symbol.callers.truncate(MOST_SHARES);
        symbol.library.truncate(MOST_SHARES);
        for name in symbol.callers.iter_mut().chain(&mut symbol.library) {
            name.name = clean(&name.name);
        }
        for line in &mut symbol.lines {
            line.text = line.text.chars().take(LONGEST_NAME).collect();
        }
    }
    let way = &mut mapped.way;
    if way.len() > LONGEST_WAY {
        way.splice(8..way.len() - (LONGEST_WAY - 8), ["...".to_string()]);
    }
    // A source this long does not fit into the text.
    if mapped.source.iter().map(String::len).sum::<usize>() > 10 * MOST_TOKENS {
        mapped.source.clear();
    }
    mapped
}

/// The two records of a profile. When they are too large the smallest calls are
/// joined, and a note says so.
fn records(owner: &str, kept: &mut Kept, mut tree: Tree) -> Result<Vec<AppRecord>> {
    let calls = tree.calls.len();
    let notes = kept.notes.clone();
    loop {
        let (head, body) = (serde_json::to_string(kept)?, serde_json::to_string(&tree)?);
        if head.len() + body.len() <= MAX_STORED {
            let record = |kind: &str, data: String| AppRecord {
                kind: kind.to_string(),
                id: kept.id.clone(),
                owner: owner.to_string(),
                seq: kept.imported_at,
                updated_at: kept.imported_at / 1000,
                data,
            };
            return Ok(vec![record(KIND, head), record(TREE, body)]);
        }
        if tree.calls.len() < 8 {
            bail!("the profile is too large to keep: its names alone need more than 2 MB");
        }
        tree = tree.largest(tree.calls.len() / 2);
        kept.notes.clone_from(&notes);
        kept.notes.push(format!(
            "To keep it under 2 MB, {} of {calls} calls, those with the smallest shares, are joined into \"{OTHER}\" under their caller.",
            calls - tree.calls.iter().filter(|c| tree.functions[c.0 as usize].name != OTHER).count()
        ));
    }
}

impl Tree {
    /// The calls of a profile by the functions they show: two lines of one
    /// function, and two closures written in one, are one call.
    fn of(profile: &Profile, mapped: &Mapped) -> Tree {
        let mut known: HashMap<Function, u32> = HashMap::new();
        let mut functions: Vec<Function> = Vec::new();
        let function_of: Vec<u32> = mapped
            .frames
            .iter()
            .zip(&profile.frames)
            .map(|(map, frame)| {
                let symbol = map.symbol.and_then(|s| mapped.symbols.get(s as usize));
                let own = map.place == Place::Own;
                let function = Function {
                    name: clean(&map.shown),
                    place: map.place,
                    path: map.path.clone().filter(|_| own),
                    line: match symbol {
                        Some(s) => u32::try_from(s.start_line).ok(),
                        None => frame.start.filter(|_| own),
                    },
                    symbol: map.symbol.filter(|s| (*s as usize) < MOST_SYMBOLS),
                };
                *known.entry(function).or_insert_with_key(|f| {
                    functions.push(f.clone());
                    functions.len() as u32 - 1
                })
            })
            .collect();
        let mut calls: Vec<(u32, u32, f64)> = Vec::new();
        let mut place: Vec<u32> = Vec::with_capacity(profile.nodes.len());
        let mut callees: HashMap<(u32, u32), u32> = HashMap::new();
        for node in &profile.nodes {
            let function = function_of[node.frame as usize];
            // The root is its own caller, and no call has been placed before it.
            let caller = place.get(node.parent as usize).copied();
            let next = calls.len() as u32;
            let at = match caller {
                None => next,
                Some(caller) => *callees.entry((caller, function)).or_insert(next),
            };
            if at == next {
                calls.push((function, caller.unwrap_or(0), 0.0));
            }
            calls[at as usize].2 += node.own;
            place.push(at);
        }
        Tree { functions, calls }
    }

    /// The weight of each call with all below it.
    fn totals(&self) -> Vec<f64> {
        let mut totals: Vec<f64> = self.calls.iter().map(|c| c.2).collect();
        for i in (1..totals.len()).rev() {
            totals[self.calls[i].1 as usize] += totals[i];
        }
        totals
    }

    /// The `most` calls with the largest shares. The weight of the others goes
    /// to a call of [`OTHER`] under the caller they leave.
    fn largest(&self, most: usize) -> Tree {
        let totals = self.totals();
        let mut order: Vec<usize> = (0..self.calls.len()).collect();
        // A caller weighs at least as much as a callee and stands before it, so
        // it is never left out before one of its callees.
        order.sort_by(|a, b| totals[*b].total_cmp(&totals[*a]).then(a.cmp(b)));
        let mut keep = vec![false; self.calls.len()];
        order.iter().take(most.max(1)).for_each(|i| keep[*i] = true);
        let mut left: BTreeMap<u32, f64> = BTreeMap::new();
        let mut place = vec![u32::MAX; self.calls.len()];
        let mut calls: Vec<(u32, u32, f64)> = Vec::new();
        for (i, (function, caller, own)) in self.calls.iter().enumerate() {
            let above = *caller as usize;
            if keep[i] {
                place[i] = calls.len() as u32;
                calls.push((*function, place[above], *own));
            } else if keep[above] {
                *left.entry(place[above]).or_default() += totals[i];
            }
        }
        let mut functions: Vec<Function> = Vec::new();
        let mut renamed: HashMap<u32, u32> = HashMap::new();
        for call in &mut calls {
            call.0 = *renamed.entry(call.0).or_insert_with(|| {
                functions.push(self.functions[call.0 as usize].clone());
                functions.len() as u32 - 1
            });
        }
        let is_other = |f: &Function| f.name == OTHER && f.path.is_none();
        let other = functions.iter().position(is_other).unwrap_or_else(|| {
            functions.push(Function {
                name: OTHER.to_string(),
                place: Place::Unknown,
                path: None,
                line: None,
                symbol: None,
            });
            functions.len() - 1
        }) as u32;
        // A caller may have such a call already.
        let known: HashMap<u32, usize> = calls
            .iter()
            .enumerate()
            .filter(|(_, c)| c.0 == other)
            .map(|(i, c)| (c.1, i))
            .collect();
        for (caller, weight) in left {
            match known.get(&caller) {
                Some(at) => calls[*at].2 += weight,
                None if weight > 0.0 => calls.push((other, caller, weight)),
                None => {}
            }
        }
        Tree { functions, calls }
    }

    /// As the profile [`layout`] reads.
    fn profile(&self, kept: &Kept) -> Profile {
        let totals = self.totals();
        let mut nodes: Vec<Node> = Vec::with_capacity(self.calls.len());
        for ((frame, parent, own), total) in self.calls.iter().zip(totals) {
            let depth = nodes.get(*parent as usize).map_or(0, |caller| caller.depth + 1);
            nodes.push(Node {
                frame: *frame,
                parent: *parent,
                depth,
                own: *own,
                total,
                lines: Vec::new(),
            });
        }
        let frames = self.functions.iter().map(|f| Frame {
            name: f.name.clone(),
            file: f.path.clone(),
            start: f.line,
            ..Frame::default()
        });
        let m = &kept.mapped;
        Profile {
            format: argus_profile::Format::Folded,
            title: m.title.clone(),
            unit: m.unit,
            measure: m.measure.clone(),
            samples: m.samples,
            sampled: m.sampled,
            recorded_at: m.recorded_at,
            recorded_on: String::new(),
            frames: frames.collect(),
            nodes,
            folded: 0,
            cut: 0,
            notes: Vec::new(),
        }
    }
}

/// The rectangles of a flame graph, at most [`MOST_BOXES`]: when there are more,
/// the narrowest are left out, as if the page were narrower.
fn boxes(profile: &Profile, width: f64) -> Vec<Rect> {
    let mut all = layout(profile, width);
    if all.len() <= MOST_BOXES {
        return all;
    }
    let mut widths: Vec<f64> = all.iter().map(|b| b.width).collect();
    widths.sort_by(|a, b| b.total_cmp(a));
    // `layout` places what is half a unit wide, so the first one too many must
    // come out just below that. A hair more than needed, for the rounding.
    let shrink = 0.5 / widths[MOST_BOXES] * (1.0 - 1e-9);
    all = layout(profile, width * shrink);
    for b in &mut all {
        b.x /= shrink;
        b.width /= shrink;
    }
    all
}

/// A name as it is kept.
fn clean(name: &str) -> String {
    without_folders(name).chars().take(LONGEST_NAME).collect()
}

/// `text` in one line, with an absolute path or an address in it cut to its last
/// part. What stands between two of them goes too: where a path ends is not
/// written, and a name less is better than a folder too many.
fn without_folders(text: &str) -> String {
    let lines: Vec<String> = text.lines().map(without_folders_in_line).collect();
    lines.join(" ")
}

fn without_folders_in_line(line: &str) -> String {
    let is_separator = |c: char| c == '/' || c == '\\';
    let begins = |at: usize| {
        let before = line[..at].chars().next_back();
        let after = line[at + 1..].chars().next();
        // `src/shop.py`, `example.com/shop` and `a / b` are not absolute.
        !before.is_some_and(|c| c.is_alphanumeric() || "_-.@)>]}".contains(c))
            && after.is_some_and(|c| !c.is_whitespace())
    };
    let Some(start) = line.char_indices().find(|(at, c)| is_separator(*c) && begins(*at)) else {
        return line.to_string();
    };
    let last = line.rfind(is_separator).unwrap_or(start.0);
    if last <= start.0 {
        return line.to_string();
    }
    // `https:`, `C:` and `~` belong to it.
    let mut front = line[..start.0].trim_end_matches('~');
    if let Some(scheme) = front.strip_suffix(':') {
        front = scheme.trim_end_matches(|c: char| c.is_ascii_alphanumeric());
    }
    format!("{front}{}", &line[last + 1..])
}

#[cfg(test)]
mod tests {
    use super::*;
    use argus_profile::read;

    const CODE: &str = "\
def price(row):
    tax = row[\"tax\"]
    return row[\"price\"] + tax


def total(rows):
    result = 0
    for row in rows:
        result += price(row)
    return result
";

    /// A folder with the code above, and a place for its profiles.
    struct Shop {
        dir: tempfile::TempDir,
        store: Store,
        profiles: Profiles,
    }

    const NOW: i64 = 1_796_700_000_000;
    const OWNER: &str = "shop";

    impl Shop {
        fn new() -> Shop {
            let dir = tempfile::tempdir().unwrap();
            std::fs::create_dir(dir.path().join("code")).unwrap();
            std::fs::write(dir.path().join("code/shop.py"), CODE).unwrap();
            let store = Store::open(&dir.path().join("usage.lbug")).unwrap();
            let profiles = Profiles::open(&store);
            Shop { dir, store, profiles }
        }

        fn root(&self) -> PathBuf {
            self.dir.path().join("code")
        }

        /// Import these stacks, in which `@` stands for the folder.
        fn import(&self, name: &str, stacks: &str, now: i64) -> Result<(Kept, usize)> {
            let file = self.dir.path().join(name);
            std::fs::write(&file, stacks.replace('@', &self.root().to_string_lossy())).unwrap();
            let root = self.root();
            let from = Import {
                file: &file,
                title: None,
                root: &root,
                service_depth: 0,
                now,
            };
            self.profiles.import(&self.store, OWNER, &from)
        }

        fn records(&self) -> Vec<AppRecord> {
            [KIND, TREE]
                .iter()
                .flat_map(|kind| self.store.list_records(kind, "", i64::MIN).unwrap())
                .collect()
        }
    }

    fn stacks(samples: usize) -> String {
        format!("total (@/shop.py:8);price (@/shop.py:2) {samples}\ntotal (@/shop.py:9) 40\n")
    }

    #[test]
    fn a_path_is_cut_to_its_last_part_wherever_it_stands() {
        for (text, expected) in [
            ("/Users/jane/shop/app.js", "app.js"),
            ("main (/home/jane doe/app.py:12)", "main (app.py:12)"),
            ("file:///Users/jane/app.js", "app.js"),
            ("https://build.example.com/static/app.js:1:2", "app.js:1:2"),
            ("at https://build.example.com/static/app.js", "at app.js"),
            ("C:\\Users\\jane\\app.cs", "app.cs"),
            ("~/shop/app.js", "app.js"),
            ("--config=/Users/jane/shop.toml", "--config=shop.toml"),
            ("node /Users/jane/a.js /Users/jane/b.js", "node b.js"),
            ("one\n/Users/jane/two", "one two"),
            // Not a path of a machine.
            ("total", "total"),
            ("src/cart/total.py", "src/cart/total.py"),
            ("../shared/total.py", "../shared/total.py"),
            ("@shop/cart/total", "@shop/cart/total"),
            (
                "example.com/shop/cart.(*Cart).Total",
                "example.com/shop/cart.(*Cart).Total",
            ),
            ("price / count", "price / count"),
            ("node:internal/modules/run_main", "node:internal/modules/run_main"),
            ("<f64 as Div>::div", "<f64 as Div>::div"),
            ("/", "/"),
            ("", ""),
        ] {
            assert_eq!(without_folders(text), expected, "{text}");
        }
    }

    #[test]
    fn nothing_of_the_machine_is_stored() {
        let shop = Shop::new();
        let speedscope = json!({
            "$schema": "https://www.speedscope.app/file-format-schema.json",
            "name": "python3 /Users/jane/secret/run.py --token hunter2",
            "exporter": "py-spy on janes-computer",
            "shared": { "frames": [
                { "name": "total", "file": shop.root().join("shop.py"), "line": 9 },
                { "name": "/Users/jane/secret/plugin.so", "file": "/Users/jane/secret/plugin.so" },
                { "name": "run", "file": "/Users/jane/venv/lib/python3.12/site-packages/lib/run.py", "line": 3 },
            ] },
            "profiles": [{ "type": "sampled", "name": "/Users/jane/secret/run.py --token hunter2", "unit": "none",
                           "startValue": 0, "endValue": 300, "samples": [[0], [0, 1], [0, 2]], "weights": [100, 100, 100] }],
        });
        let (kept, _) = shop
            .import("monday run.speedscope.json", &speedscope.to_string(), NOW)
            .unwrap();
        assert_eq!(
            (kept.mapped.title.as_str(), kept.file.as_str()),
            ("monday run", "monday run.speedscope.json")
        );
        let records = shop.records();
        assert_eq!(records.len(), 2);
        for record in records {
            for word in [
                "/Users",
                "jane",
                "secret",
                "hunter2",
                "--token",
                "computer",
                &*shop.dir.path().to_string_lossy(),
            ] {
                assert!(!record.data.contains(word), "{word} in {}", record.data);
            }
            assert_eq!((record.owner.as_str(), record.seq), (OWNER, NOW));
        }
        assert_eq!(kept.mapped.symbols[0].path, "shop.py");
    }

    #[test]
    fn a_time_the_file_does_not_say_is_the_one_it_was_written_at() {
        let shop = Shop::new();
        let file = shop.dir.path().join("a.folded");
        let root = shop.root();
        std::fs::write(&file, stacks(400).replace('@', &root.to_string_lossy())).unwrap();
        let written = std::time::UNIX_EPOCH + Duration::from_millis(NOW as u64 - 5 * DAY as u64);
        std::fs::File::options()
            .write(true)
            .open(&file)
            .unwrap()
            .set_modified(written)
            .unwrap();
        let from = |now| Import {
            file: &file,
            title: Some(" a  title "),
            root: &root,
            service_depth: 0,
            now,
        };
        let (kept, _) = shop.profiles.import(&shop.store, OWNER, &from(NOW)).unwrap();
        assert_eq!(
            (kept.mapped.recorded_at, kept.mapped.time_of_file),
            (Some(NOW - 5 * DAY), true)
        );
        assert!(
            kept.notes[0].contains("the time its file was last written"),
            "{:?}",
            kept.notes
        );
        assert_eq!(kept.mapped.title, "a  title");
        // A file from tomorrow was not recorded tomorrow.
        let (kept, _) = shop.profiles.import(&shop.store, OWNER, &from(NOW - 9 * DAY)).unwrap();
        assert_eq!(kept.mapped.recorded_at, Some(NOW - 9 * DAY));
    }

    #[test]
    fn the_newest_twenty_are_kept_and_survive_a_restart() {
        let shop = Shop::new();
        let other = shop.import("other.folded", &stacks(300), NOW).unwrap().0;
        shop.profiles.delete(&shop.store, &other.id).unwrap();
        assert!(shop.records().is_empty());
        let mut ids = Vec::new();
        for i in 0..KEPT + 2 {
            // All in the same millisecond: they still have an order.
            let (kept, dropped) = shop.import(&format!("run{i}.folded"), &stacks(300 + i), NOW).unwrap();
            assert_eq!(dropped, usize::from(i >= KEPT), "{i}");
            ids.push(kept.id);
        }
        // The same file again takes the place of the first and drops none.
        let (again, dropped) = shop.import("again.folded", &stacks(310), NOW).unwrap();
        assert_eq!((again.id.as_str(), dropped), (ids[10].as_str(), 0));
        assert_eq!(shop.records().len(), 2 * KEPT);
        let listed = |p: &Profiles| -> Vec<Kept> { p.of(OWNER).to_vec() };
        let kept = listed(&shop.profiles);
        assert_eq!(listed(&Profiles::open(&shop.store)), kept);
        let mut found: Vec<&str> = kept.iter().map(|k| k.id.as_str()).collect();
        let mut expected: Vec<&str> = ids[2..].iter().map(String::as_str).collect();
        found.sort_unstable();
        expected.sort_unstable();
        assert_eq!(found, expected);
        assert!(shop.profiles.find(&ids[0]).is_err());
        assert!(!shop.profiles.delete(&shop.store, &ids[0]).unwrap());
        // A record of another version costs no other profile.
        let broken = AppRecord {
            kind: KIND.into(),
            id: "x".into(),
            owner: OWNER.into(),
            data: "{}".into(),
            ..AppRecord::default()
        };
        shop.store.put_records(&[broken]).unwrap();
        assert_eq!(listed(&Profiles::open(&shop.store)), kept);
    }

    /// A tree written as lines `caller>function own`, `-` for the root.
    fn tree(stacks: &str) -> Tree {
        let profile = read(stacks.as_bytes()).unwrap();
        let mapped = argus_profile::map(&profile, &[], Path::new("/nowhere"));
        Tree::of(&profile, &mapped)
    }

    fn ways(tree: &Tree) -> Vec<(String, f64)> {
        let name = |i: u32| tree.functions[tree.calls[i as usize].0 as usize].name.clone();
        let mut out: Vec<(String, f64)> = Vec::new();
        for (i, (_, caller, own)) in tree.calls.iter().enumerate() {
            let way = match i {
                0 => name(0),
                _ => format!("{} {}", out[*caller as usize].0, name(i as u32)),
            };
            out.push((way, *own));
        }
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    #[test]
    fn the_smallest_calls_are_joined_under_their_caller_and_no_weight_is_lost() {
        let lines = [
            "main;a 50",
            "main;a;x 30",
            "main;a;y 4",
            "main;a;y;z 2",
            "main;b 3",
            "main;c 1",
            "main 10",
        ];
        let full = tree(&lines.join("\n"));
        assert_eq!(full.calls.len(), 8);
        let small = full.largest(4);
        let expected = [
            ("(all)", 0.0),
            ("(all) main", 10.0),
            ("(all) main (other)", 4.0),
            ("(all) main a", 50.0),
        ];
        let mut expected: Vec<(String, f64)> = expected.map(|(way, own)| (way.to_string(), own)).to_vec();
        expected.extend([
            ("(all) main a (other)".to_string(), 6.0),
            ("(all) main a x".to_string(), 30.0),
        ]);
        assert_eq!(ways(&small), expected);
        assert_eq!(small.totals()[0], full.totals()[0]);
        // Joined once more, what was joined before stays one call.
        let smaller = small.largest(3);
        let expected = [
            ("(all)", 0.0),
            ("(all) main", 10.0),
            ("(all) main (other)", 4.0),
            ("(all) main a", 50.0),
            ("(all) main a (other)", 36.0),
        ];
        assert_eq!(ways(&smaller), expected.map(|(way, own)| (way.to_string(), own)));
        // The order of the stacks changes nothing.
        let mut turned = lines;
        turned.reverse();
        assert_eq!(ways(&tree(&turned.join("\n")).largest(4)), ways(&small));
    }

    #[test]
    fn a_profile_too_large_to_keep_is_folded_and_says_so() {
        let shop = Shop::new();
        let long = "a_rather_long_name_of_a_library_function_that_takes_its_room_in_every_record_it_is_in";
        let mut text = stacks(4000);
        for i in 0..40_000 {
            text.push_str(&format!("total (@/shop.py:8);{long}_{i} {}\n", 1 + i % 3));
        }
        let (kept, _) = shop.import("large.folded", &text, NOW).unwrap();
        let records = shop.records();
        let size: usize = records.iter().map(|r| r.data.len()).sum();
        assert!((MAX_STORED / 4..=MAX_STORED).contains(&size), "{size}");
        let note = kept.notes.last().unwrap();
        assert!(
            note.starts_with("To keep it under 2 MB, ")
                && note.ends_with("joined into \"(other)\" under their caller."),
            "{note}"
        );
        assert_eq!(kept.notes.len(), 2, "the other one is the time of the file");
        let tree: Tree = serde_json::from_str(&records[1].data).unwrap();
        assert_eq!(tree.totals()[0], kept.mapped.total, "no weight is lost");
        let joined: usize = note.split([' ', ',']).filter_map(|w| w.parse().ok()).nth(1).unwrap();
        assert_eq!(joined, 40_003 - (tree.calls.len() - 1), "{note}");
    }

    #[test]
    fn a_page_gets_at_most_4000_boxes_the_widest() {
        let mut text = String::new();
        for i in 0..9_000u32 {
            text.push_str(&format!("main;f{};g{i} {}\n", i % 90, 100 + i * 7919 % 1000));
        }
        let shop = Shop::new();
        let (kept, _) = shop.import("wide.folded", &text, NOW).unwrap();
        let profile = tree(&text).profile(&kept);
        let all = layout(&profile, 100_000.0);
        assert!(all.len() > 9_000);
        let drawn = boxes(&profile, 100_000.0);
        assert!(
            (MOST_BOXES - 100..=MOST_BOXES).contains(&drawn.len()),
            "{}",
            drawn.len()
        );
        assert!((drawn[0].width - 100_000.0).abs() < 1e-6);
        // None that is drawn is narrower than one that is not.
        let narrowest = drawn.iter().map(|b| b.total).fold(f64::INFINITY, f64::min);
        let mut totals: Vec<f64> = all.iter().map(|b| b.total).collect();
        totals.sort_by(|a, b| b.total_cmp(a));
        assert!(totals[drawn.len()] < narrowest);
        for b in &drawn[1..] {
            let caller = &drawn[b.parent as usize];
            assert!(b.x >= caller.x - 1e-6 && b.x + b.width <= caller.x + caller.width + 1e-6);
        }
        // Few enough are drawn as wide as was asked.
        assert_eq!(boxes(&profile, 100.0), layout(&profile, 100.0));
    }

    /// Callers first, each call once with its own weight: what adds up to the
    /// whole, also for a profile of more calls than a page gets as boxes.
    #[test]
    fn a_page_that_draws_itself_gets_every_call() {
        let shop = Shop::new();
        let many: String = (0..5_000).map(|i| format!("main;step_{i} 1\n")).collect();
        let (kept, _) = shop.import("many.folded", &many, NOW).unwrap();
        let answer = shop.profiles.calls(&shop.store, &kept, None).unwrap();
        let calls = answer["calls"].as_array().unwrap();
        assert_eq!((calls.len(), &answer["compared"]), (5_002, &json!(false)));
        assert_eq!(
            (&calls[0][1], &calls[1][1], &calls[2][1]),
            (&json!(0), &json!(0), &json!(1))
        );
        let own: f64 = calls.iter().map(|c| c[2].as_f64().unwrap()).sum();
        assert_eq!(own, 5_000.0);
        let functions = answer["functions"].as_array().unwrap();
        let name = |call: usize| &functions[calls[call][0].as_u64().unwrap() as usize]["name"];
        assert_eq!((name(0), name(1)), (&json!("(all)"), &json!("main")));
        assert_eq!(answer["profile"], kept.head());
    }

    #[test]
    fn a_project_is_known_by_its_main_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let base = dir.path().canonicalize().unwrap();
        let (main, tree, plain) = (base.join("main"), base.join("trees/one"), base.join("plain"));
        for folder in [main.join("src/deep"), base.join("trees"), plain.clone()] {
            std::fs::create_dir_all(folder).unwrap();
        }
        let git = |args: &[&str]| {
            let out = std::process::Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args(args)
                .current_dir(&main)
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        };
        git(&["init", "-q"]);
        git(&["commit", "-q", "--allow-empty", "-m", "first"]);
        git(&["worktree", "add", "-q", &tree.to_string_lossy()]);
        std::fs::create_dir(tree.join("src")).unwrap();
        assert!(tree.join(".git").is_file());
        for folder in [&main, &main.join("src/deep"), &tree, &tree.join("src")] {
            assert_eq!(project_folder(folder), main, "{}", folder.display());
        }
        assert_eq!(project_folder(&plain), plain);
        // A submodule has such a file too, and is a repository of its own.
        std::fs::write(plain.join(".git"), "gitdir: ../main/.git/modules/plain\n").unwrap();
        assert_eq!(project_folder(&plain), plain);
    }

    #[test]
    fn only_a_file_of_a_profile_is_read() {
        let shop = Shop::new();
        let root = shop.root();
        let import = |file: &Path| {
            let from = Import {
                file,
                title: None,
                root: &root,
                service_depth: 0,
                now: NOW,
            };
            format!("{:#}", shop.profiles.import(&shop.store, OWNER, &from).unwrap_err())
        };
        assert!(import(&root).ends_with("is not a file"));
        assert!(import(&root.join("gone")).starts_with("cannot read"));
        let code = import(&root.join("shop.py"));
        assert!(!code.contains("tax"), "{code}");
        let huge = shop.dir.path().join("huge");
        std::fs::File::create(&huge)
            .unwrap()
            .set_len(MAX_BYTES as u64 + 1)
            .unwrap();
        assert!(import(&huge).contains("is larger than 64 MB"));
        assert!(shop.records().is_empty());
    }

    #[test]
    fn the_names_samply_writes_are_found_beside_its_recording() {
        let dir = tempfile::tempdir().unwrap();
        let write = |name: &str| std::fs::write(dir.path().join(name), name).unwrap();
        let beside = |name: &str| symbols_beside(&dir.path().join(name)).map(|b| String::from_utf8(b).unwrap());
        assert_eq!(beside("run.json.gz"), None);
        write("run.syms.json");
        assert_eq!(beside("run.json.gz").as_deref(), Some("run.syms.json"));
        write("run.json.syms.json");
        for name in ["run.json.gz", "run.json"] {
            assert_eq!(beside(name).as_deref(), Some("run.json.syms.json"), "{name}");
        }
        assert_eq!(beside("other.json"), None);
    }

    #[test]
    fn of_a_large_program_the_heaviest_functions_and_the_ends_of_a_deep_way_are_kept() {
        let shop = Shop::new();
        let mut code = String::new();
        let mut text = String::new();
        for i in 0..MOST_SYMBOLS + 20 {
            code.push_str(&format!("def f{i}():\n    return {i}\n"));
            text.push_str(&format!("f{i} (@/many.py:{}) {}\n", 2 * i + 2, 10 + i));
        }
        std::fs::write(shop.root().join("many.py"), code).unwrap();
        let (kept, _) = shop.import("many.folded", &text, NOW).unwrap();
        assert_eq!(kept.mapped.symbols.len(), MOST_SYMBOLS);
        // The twenty lightest are the ones left out.
        assert_eq!(kept.mapped.symbols[0].name, format!("f{}", MOST_SYMBOLS + 19));
        assert_eq!(kept.mapped.symbols[MOST_SYMBOLS - 1].name, "f20");

        let way: Vec<String> = (0..500).map(|i| i.to_string()).collect();
        let mut mapped = kept.mapped.clone();
        mapped.way = way.clone();
        mapped.source = vec!["x".repeat(20 * MOST_TOKENS)];
        let trimmed = trimmed(mapped);
        assert_eq!(trimmed.way.len(), LONGEST_WAY + 1);
        assert_eq!((&trimmed.way[..8], trimmed.way[8].as_str()), (&way[..8], "..."));
        assert_eq!(trimmed.way[9..], way[500 - (LONGEST_WAY - 8)..]);
        assert!(trimmed.source.is_empty());
    }

    #[test]
    fn the_counters_are_said_in_words() {
        let mut notes = ProfileNotes::default();
        let words = |notes: &ProfileNotes, mode, packs| in_words(notes, mode, packs);
        assert_eq!(
            words(&notes, Trial::Shadow, true),
            ("No message about speed yet.".into(), String::new())
        );
        assert_eq!(words(&notes, Trial::Off, true).0, "Off: nothing is worked out.");
        assert_eq!(
            words(&notes, Trial::On, false).0,
            "Not sent: \"Add graph context\" is off."
        );
        let one = |silent: &[(&str, u64)], would_add| ProfileNotes {
            asked: would_add + silent.iter().map(|s| s.1).sum::<u64>(),
            would_add,
            tokens_would_add: 300 * would_add,
            microseconds: 4000,
            slowest_microseconds: 2500,
            silent: silent.iter().map(|(k, n)| (k.to_string(), *n)).collect(),
            ..ProfileNotes::default()
        };
        notes.add(&one(&[("no_profile", 2)], 1));
        notes.add(&one(&[("too_old", 3), ("from_the_future", 1), ("no_profile", 1)], 0));
        let (head, detail) = words(&notes, Trial::Shadow, true);
        assert_eq!(
            head,
            "1 of 8 messages about speed would have got a text of 300 tokens on average. Nothing was sent."
        );
        assert_eq!(detail, "Nothing to say to the others: no profile of the folder 3, recorded more than 30 days ago 3, from_the_future 1. Reading took 1.0 ms on average, 2.5 ms at most.");
        (notes.added, notes.tokens) = (2, 500);
        assert_eq!(words(&notes, Trial::Trial, true).0, "2 of 8 messages about speed got a text of 250 tokens on average; 1 of 8 messages about speed would have got a text of 300 tokens on average.");
        // Every reason the code can give has words.
        for why in [
            Why::NoProfile,
            Why::TooOld(1),
            Why::Slow,
            Why::Failed(String::new()),
            Why::NoGraph(String::new()),
            Why::Says(Silence::FewSamples {
                samples: 1,
                sampled: true,
            }),
            Why::Says(Silence::NoOwnCode),
            Why::Says(Silence::Unnamed(0.5)),
            Why::Says(Silence::NotTied),
            Why::Says(Silence::Changed),
            Why::Says(Silence::WrittenSince),
            Why::Says(Silence::AllSmall),
            Why::Says(Silence::TooLong(1)),
        ] {
            assert!(REASONS.iter().any(|(key, _)| *key == why.key()), "{}", why.key());
        }
    }
}
