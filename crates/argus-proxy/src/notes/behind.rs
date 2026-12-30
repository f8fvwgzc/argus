//! The notes behind a tool output: the old tables closest to one that an edit
//! just added, the names of all tables when a file of the database is first
//! read, and a function that was written a second time.
//!
//! They stand where the thing was just done and the next step is still open,
//! with the role `developer`: in the middle of a turn a message of the user
//! would open the next one. Everything here is a fact about the tree as it is,
//! with the place to look it up; what follows from it is left to the model.
//!
//! What was found is counted also when nothing is sent, and again with every
//! later state of the graph: whether the new thing is gone by then, calls the
//! old one, or the old table was altered. That says what happened and not why.
//!
//! Reading the schema, comparing functions and looking them up again are done
//! beside the requests ([`super::beside`]): a request takes what is ready.

use super::beside::{Desk, Lane, ReadSchema};
use super::{
    coin, reads_of, work_of, Around, Did, Note, Places, Request, Trial, Work, LINE_INTRO, MAX_SCRIPT_STRINGS, PATCH,
};
use crate::command::{patched_in, path_words, script_patches, script_strings, statements};
use crate::responses::Ran;
use crate::session::{same_path, without_context_tags, Graph, Options};
use argus_core::inside::read_inside;
use argus_core::names::Marker;
use argus_core::schema::{compared, last_part, Database, Place, Schema, SchemaSource, Table};
use argus_core::{content_hash, Direction, EdgeType, NodeRec};
use argus_retrieve::budget::count;
use argus_retrieve::near_tables;
use argus_retrieve::same::{self, Level, Same, SameOptions};
use argus_store::GraphStore;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// Notes of this file in one conversation at most, things told in one of them,
/// and its tokens with the frame.
const NOTES_AT_MOST: usize = 3;
const THINGS_AT_MOST: usize = 2;
const NOTE_TOKENS: usize = 220;
/// How long a request may wait for them ([`Options::note_time`]).
pub const NOTE_TIME: Duration = Duration::from_millis(50);
/// Old tables named beside a new one, and columns shown of each, the most
/// first: the first that fits is taken.
const SHAPES_OF_TWO: [(usize, usize); 2] = [(2, 8), (2, 5)];
const SHAPES_OF_ONE: [(usize, usize); 4] = [(3, 8), (3, 5), (2, 5), (1, 5)];
/// Tables named at most when all are named.
const NAMES_AT_MOST: usize = 60;
/// Characters of a name or a path at most: both are the project's to choose.
const NAME_CHARS: usize = 120;
/// Pairs of functions from this likeness on are counted. Only those with the
/// same code are told: of the others every second one is no repeat.
const ALIKE_FROM: f64 = 0.60;
/// The edits a new table is looked for in: the graph can be some requests
/// behind. A longer text is no edit by hand.
const EDITS_KEPT: usize = 20;
/// Requests that ask which functions are new again when there was no time: the
/// first question about a repository reads all of it, and that goes on beside
/// the conversation.
const TRIES_AT_MOST: u8 = 5;
const EDIT_BYTES: usize = 200_000;

// ---------------------------------------------------------------------------
// What is kept
// ---------------------------------------------------------------------------

/// How the functions of some files are compared with all others.
pub type FindSame = fn(&dyn GraphStore, &Path, &[String], &SameOptions) -> anyhow::Result<Option<Vec<Same>>>;

/// How functions that were written twice are found: the two functions of
/// [`argus_retrieve::same`]. A test gives its own.
#[derive(Debug, Clone, Copy)]
pub struct SameCode {
    pub find: FindSame,
    /// The pair as it is on disk now; `None` when one of the two is gone or is
    /// other code.
    pub now: fn(&Path, &Same) -> Option<Same>,
}

impl Default for SameCode {
    fn default() -> Self {
        SameCode {
            find: same::same_code,
            now: same::now,
        }
    }
}

/// What a note behind a tool output is about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// The old tables closest to a new one.
    #[default]
    Tables,
    /// The names of all tables of a database.
    Names,
    /// Functions with the same code.
    Same,
}

impl Kind {
    /// The setting it runs under.
    fn mode(self, opts: &Options) -> Trial {
        match self {
            Kind::Tables | Kind::Names => opts.table_notes,
            Kind::Same => opts.duplicate_notes,
        }
    }

    /// The name of the setting's coin.
    fn test(self) -> &'static str {
        match self {
            Kind::Tables | Kind::Names => "table notes",
            Kind::Same => "duplicate notes",
        }
    }

    /// It goes out in this conversation.
    fn is_sent(self, opts: &Options) -> bool {
        opts.inject_context
            && !opts.holdout
            && match self.mode(opts) {
                Trial::On => true,
                // Copies and sub-agents fall on the same side.
                Trial::Trial => coin(self.test(), &opts.family),
                Trial::Off | Trial::Shadow => false,
            }
    }
}

/// A note behind a tool output, sent or not, and what came of it. Kept with the
/// conversation's record: names and places of the project, never its code.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Told {
    pub kind: Kind,
    pub sent: bool,
    pub tokens: u64,
    pub things: Vec<Thing>,
}

/// One new table or function, and the old ones that were named beside it. For
/// the names of all tables: the database.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Thing {
    /// What it is told once by.
    pub about: String,
    /// The table's name, or the function's id in the graph.
    pub new: String,
    pub old: Vec<Old>,
    /// Codex had read one of the old ones before, as far as its calls since
    /// the last compaction say.
    pub had_read: bool,
    /// As of the last state of the graph that a request saw: the new one is
    /// gone, it calls the old one, an old table has other columns.
    pub new_gone: bool,
    pub calls_old: bool,
    pub old_changed: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Old {
    /// The table's name, or the function's id in the graph.
    pub name: String,
    /// A hash of the table's columns when it was named, "" for a function.
    pub columns: String,
}

/// Counts of one kind of note.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct NoteCounts {
    /// New tables, pairs of functions, or databases whose files were read.
    pub found: u64,
    /// Notes sent, and their tokens (part of those of all notes).
    pub added: u64,
    pub tokens: u64,
    /// Notes that were worked out and not sent, and their tokens.
    pub would_add: u64,
    pub tokens_would_add: u64,
    /// Reads of the graph for it that a request took the answer of, how long
    /// they took together, and the slowest of them. In the daemon they are
    /// done beside the requests.
    pub looks: u64,
    pub microseconds: u64,
    pub slowest_microseconds: u64,
    /// The longest a request waited for them.
    pub slowest_wait_microseconds: u64,
    /// Why there was nothing to say about what was found, by reason.
    pub silent: BTreeMap<String, u64>,
}

impl NoteCounts {
    pub fn add(&mut self, other: &NoteCounts) {
        self.found += other.found;
        self.added += other.added;
        self.tokens += other.tokens;
        self.would_add += other.would_add;
        self.tokens_would_add += other.tokens_would_add;
        self.looks += other.looks;
        self.microseconds += other.microseconds;
        self.slowest_microseconds = self.slowest_microseconds.max(other.slowest_microseconds);
        self.slowest_wait_microseconds = self.slowest_wait_microseconds.max(other.slowest_wait_microseconds);
        for (reason, n) in &other.silent {
            *self.silent.entry(reason.clone()).or_default() += n;
        }
    }

    fn say_nothing(&mut self, why: &str, about: usize) {
        if about > 0 {
            *self.silent.entry(why.to_string()).or_default() += about as u64;
        }
    }

    /// A read that took `took` was taken.
    fn looked(&mut self, took: Duration) {
        let took = took.as_micros() as u64;
        self.looks += 1;
        self.microseconds += took;
        self.slowest_microseconds = self.slowest_microseconds.max(took);
    }

    /// A request asked for a read at `since` and has the answer, or knows
    /// that it has none yet.
    fn waited(&mut self, since: Instant) {
        let waited = since.elapsed().as_micros() as u64;
        self.slowest_wait_microseconds = self.slowest_wait_microseconds.max(waited);
    }
}

/// The counts of every kind.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BehindCounts {
    pub tables: NoteCounts,
    pub names: NoteCounts,
    pub same: NoteCounts,
}

impl BehindCounts {
    pub fn add(&mut self, other: &BehindCounts) {
        self.tables.add(&other.tables);
        self.names.add(&other.names);
        self.same.add(&other.same);
    }

    fn of(&mut self, kind: Kind) -> &mut NoteCounts {
        match kind {
            Kind::Tables => &mut self.tables,
            Kind::Names => &mut self.names,
            Kind::Same => &mut self.same,
        }
    }
}

/// A call that may have changed files, as the model wrote it.
#[derive(Debug, Clone)]
pub(crate) struct Edit {
    /// The patch, the command line or the script.
    text: Arc<str>,
    workdir: Option<String>,
}

impl Edit {
    pub(crate) fn new(text: &str, workdir: Option<&str>) -> Edit {
        // A patch inside a string has its line breaks written `\n`.
        let text = match text {
            long if long.len() > EDIT_BYTES => "".into(),
            quoted if quoted.contains("*** Begin Patch\\n") => quoted.replace("\\n", "\n").into(),
            text => text.into(),
        };
        Edit {
            text,
            workdir: workdir.map(str::to_string),
        }
    }

    /// Of a code-mode script: its patches, or all of it when it has none. One
    /// that cannot be read is taken as the script has it.
    pub(crate) fn of_script(script: &str) -> Edit {
        if script.len() > EDIT_BYTES || !script.contains(PATCH) {
            return Edit::new(script, None);
        }
        let (mut patches, beside) = script_patches(script);
        if patches.is_empty() || beside.contains(PATCH) {
            patches.push(Edit::new(&beside, None).text.to_string());
        }
        Edit {
            text: patches.join("\n").into(),
            workdir: None,
        }
    }

    fn is_patch(&self) -> bool {
        self.text.contains(PATCH)
    }

    /// The lines of a patch that start with `sign`, without it.
    fn lines(&self, sign: char) -> impl Iterator<Item = &str> {
        self.text.lines().filter_map(move |line| line.strip_prefix(sign))
    }

    /// The files it names, as written there.
    fn files(&self) -> Vec<String> {
        if self.is_patch() {
            patched_in(&self.text)
        } else {
            path_words(&self.text)
        }
    }

    fn names_file(&self, file: &str) -> bool {
        self.files().iter().any(|written| same_path(written, file))
    }

    /// The lines a patch adds, under the file it adds them to, as written there.
    pub(super) fn added(&self) -> Vec<(String, Vec<&str>)> {
        let mut out: Vec<(String, Vec<&str>)> = Vec::new();
        for line in self.text.lines() {
            if let Some((added, (_, lines))) = line.strip_prefix('+').zip(out.last_mut()) {
                lines.push(added);
            } else if line.starts_with("*** ") {
                out.extend(patched_in(line).pop().map(|file| (file, Vec::new())));
            }
        }
        out
    }

    /// `word` stands in what it wrote: the added lines of a patch, or all of
    /// any other text.
    fn wrote(&self, word: &str) -> bool {
        if self.is_patch() {
            self.lines('+').any(|line| has_word(line, word))
        } else {
            has_word(&self.text, word)
        }
    }
}

/// `word` stands in `text` whole, in any case.
pub(super) fn has_word(text: &str, word: &str) -> bool {
    let of_a_name = |c: char| c.is_alphanumeric() || c == '_';
    let (text, word) = (text.to_lowercase(), word.to_lowercase());
    !word.is_empty()
        && text
            .match_indices(&word)
            .any(|(at, _)| !text[..at].ends_with(of_a_name) && !text[at + word.len()..].starts_with(of_a_name))
}

/// What a conversation remembers for these notes while the daemon runs.
/// Cloned with every request, so that a refused one can be undone.
#[derive(Debug, Clone, Default)]
pub(super) struct Kept {
    /// The folder of the graph that was read last, and the run that wrote it.
    at: Option<(PathBuf, String)>,
    /// What tells a new table from an old one; `None` until it was read once.
    tables: Option<Arc<Tables>>,
    /// The run of the last schema that was taken, whether it could be read or not.
    schema_run: Option<String>,
    /// The runs whose schema was asked for and not taken yet, and when each
    /// was first asked for, the oldest first.
    schema_asked: Vec<(String, Instant)>,
    /// The last edits, the newest last.
    edits: Arc<Vec<Edit>>,
    /// Files of edits whose functions were not compared yet, how often there
    /// was no time for it, and whether a comparison was asked for whose answer
    /// was not taken yet.
    changed: Arc<BTreeSet<String>>,
    tries: u8,
    asked: bool,
    /// Functions written twice that were not told yet, and those of them
    /// whose old one was written in the conversation too, by [`about_pair`].
    waiting: Arc<Vec<Waiting>>,
    both_new: Arc<BTreeSet<String>>,
    /// The run in which the functions that were told were looked up last.
    checked: Option<String>,
    /// What was found and is not looked at again, by [`Thing::about`].
    met: Arc<BTreeSet<String>>,
    /// The notes so far, sent or not.
    pub told: Arc<Vec<Told>>,
}

/// The schema as it was read last, and the names of every table there ever was
/// in it.
#[derive(Debug)]
struct Tables {
    seen: BTreeSet<String>,
    schema: Arc<Schema>,
}

/// A pair of functions that waits to be told, and the run of the graph whose
/// files it was found in: a pair of an earlier run is looked at again.
#[derive(Debug, Clone)]
struct Waiting {
    same: Same,
    run: String,
}

/// What one request found out.
#[derive(Debug, Default)]
pub(super) struct Behind {
    pub kept: Kept,
    pub counts: BehindCounts,
}

// ---------------------------------------------------------------------------
// One request
// ---------------------------------------------------------------------------

/// A note that could go out behind this request's last output.
struct Ready {
    kind: Kind,
    text: String,
    tokens: usize,
    things: Vec<Thing>,
}

impl Request {
    /// Brings what the conversation remembers up to this request, and returns
    /// the note to add behind its last output when it is `asked_for` there.
    /// The first call of a request does the work; later ones do nothing.
    pub(super) fn look_behind(&mut self, asked_for: bool, around: &Around) -> Option<Note> {
        let opts = around.opts;
        if self.behind.is_some() || opts.asked != super::Asked::Work {
            return None;
        }
        let mut behind = Behind {
            kept: around.memory.behind.clone(),
            ..Behind::default()
        };
        if opts.table_notes == Trial::Off && opts.duplicate_notes == Trial::Off {
            // What was there before says nothing once it is switched on again.
            behind.kept = Kept {
                told: behind.kept.told,
                ..Kept::default()
            };
        } else if around.memory.met {
            behind.kept.take_edits(&self.edits);
        }
        let note = around
            .graph
            .and_then(|graph| self.look(graph, asked_for, around, &mut behind));
        self.behind = Some(behind);
        note
    }

    /// [`Request::look_behind`] in a request that no note can be added to.
    pub(crate) fn only_look(&mut self, around: &Around) {
        self.look_behind(false, around);
    }

    /// What this request counted, for the conversation's totals.
    pub(crate) fn counted_behind(&self) -> Option<&BehindCounts> {
        self.behind.as_ref().map(|b| &b.counts)
    }

    fn look(&self, graph: &Graph, asked_for: bool, around: &Around, b: &mut Behind) -> Option<Note> {
        let opts = around.opts;
        let until = Instant::now() + opts.note_time;
        if opts.table_notes == Trial::Off && opts.duplicate_notes == Trial::Off {
            return None;
        }
        // A graph that is being written, or was left half written, says
        // nothing about what is new.
        let run = argus_retrieve::finished_run(graph.store).ok().flatten()?;
        let at = (graph.root.to_path_buf(), run.id.clone());
        if b.kept.at.as_ref().is_some_and(|(root, _)| *root != at.0) {
            b.kept = Kept {
                told: b.kept.told.clone(),
                ..Kept::default()
            };
        }
        let desk = desk_of(graph, opts, until);
        // A request waits for this work only as long as a note it sends may
        // take; one that sends none of the kind does not wait at all.
        let wait = |kind: Kind| if kind.is_sent(opts) { until } else { Instant::now() };
        let mut new_tables = Vec::new();
        let mut tables_late = false;
        let changed = b.kept.at.as_ref() != Some(&at);
        if opts.table_notes != Trial::Off {
            (new_tables, tables_late) = take_tables(&desk, &run.id, opts, wait(Kind::Tables), b);
        } else if changed {
            b.kept.tables = None;
            b.kept.schema_run = None;
            b.kept.schema_asked.clear();
        }
        look_up_told(&desk, &run.id, &mut b.kept);
        let compare = opts.duplicate_notes != Trial::Off && (changed || b.kept.tries > 0 || b.kept.asked);
        if changed {
            b.kept.at = Some(at);
        }
        let cwd = self.cwd.as_deref();
        // Between the two patches of a move the code is there twice: it is
        // told when the model looks at something.
        let settled = self.edits.is_empty();
        // A pair is told only behind an output that is no edit, so a request
        // without a place for it, or with an edit, does not wait for the
        // comparison: a later request takes what it found.
        let same_until = if asked_for && settled {
            wait(Kind::Same)
        } else {
            Instant::now()
        };
        let compared = |b: &mut Behind| {
            if compare {
                compare_functions(&desk, &run.id, graph.root, cwd, opts, same_until, b);
            }
        };

        let mut places = Places::new(Some(graph.root), cwd);
        if !asked_for {
            b.counts.tables.say_nothing("no_place", new_tables.len());
            compared(b);
            return None;
        }
        let looked_at = self.looked_at(&mut places, b);
        if !compare && new_tables.is_empty() && looked_at.is_none() && (!settled || b.kept.waiting.is_empty()) {
            return None;
        }
        let work = work_of(&self.steps, &HashMap::new(), &mut places, until);
        let mut sent: Option<Ready> = None;
        let mut unsent: Option<Ready> = None;
        for kind in [Kind::Tables, Kind::Same, Kind::Names] {
            // Only now: it can take all the time there is, and a table is new only once.
            if kind == Kind::Same {
                compared(b);
            }
            let is_late = Instant::now() > until;
            // The table's own file is open now; the others can wait.
            let place = if kind.is_sent(opts) { &mut sent } else { &mut unsent };
            if place.is_some() || kind.mode(opts) == Trial::Off {
                continue;
            }
            let full = is_full(kind, opts, around, &b.kept.told);
            *place = match kind {
                Kind::Tables if is_late || tables_late => {
                    b.counts.tables.say_nothing("slow", new_tables.len());
                    None
                }
                // Pairs wait for the next request, and names for the next look at
                // a file of the database.
                Kind::Same | Kind::Names if is_late => None,
                Kind::Tables => tell_tables(&new_tables, &work, around.marker, full, &mut b.counts.tables),
                Kind::Same if settled => {
                    let wait = wait(Kind::Same);
                    tell_functions(&desk, &run.id, opts, &work, around.marker, full, wait, b)
                }
                Kind::Same => None,
                Kind::Names => looked_at
                    .as_ref()
                    .and_then(|database| tell_names(database, &work, around.marker, full, b)),
            };
        }
        if let Some(ready) = unsent {
            let counts = b.counts.of(ready.kind);
            counts.would_add += 1;
            counts.tokens_would_add += ready.tokens as u64;
            b.kept.remember(&ready, false);
        }
        let ready = sent?;
        let counts = b.counts.of(ready.kind);
        counts.added += 1;
        counts.tokens += ready.tokens as u64;
        b.kept.remember(&ready, true);
        Some(Note {
            text: ready.text,
            role: "developer",
            about: ready.things.into_iter().map(|t| t.about).collect(),
            ..Note::default()
        })
    }

    /// The database one of whose files the model has just read for the first
    /// time, until the names of one were told.
    fn looked_at(&self, places: &mut Places, b: &Behind) -> Option<Database> {
        if b.kept.told.iter().any(|t| t.kind == Kind::Names) {
            return None;
        }
        let known = b.kept.tables.as_ref()?;
        let read = self.just_read(places);
        let databases = known.schema.databases.iter();
        let mut new = databases.filter(|d| !b.kept.met.contains(&about_names(d)));
        new.find(|d| files_of(d).any(|file| read.contains(file))).cloned()
    }

    /// The files whose content the new outputs of this request show. Only of
    /// commands that can be read with certainty: one that cannot may as well
    /// have written the file it names.
    fn just_read(&self, places: &mut Places) -> BTreeSet<String> {
        let mut read = BTreeSet::new();
        let mut look = |ran: &Ran| {
            if statements(&ran.command).is_some() {
                read.extend(reads_of(ran, places).0);
            }
        };
        for output in &self.outputs {
            let Some(step) = self.steps.iter().find(|s| s.call_id == output.call_id) else {
                continue;
            };
            match &step.did {
                Did::Ran(commands, _) => commands.iter().for_each(&mut look),
                // A loop over a list of commands.
                Did::Script(text) => {
                    for command in script_strings(text, MAX_SCRIPT_STRINGS) {
                        look(&Ran { command, workdir: None });
                    }
                }
                Did::Patched(_) | Did::GraphSearch | Did::Other => {}
            }
        }
        read
    }
}

/// Where the slow work on `graph` is done, which may take until `until` when
/// it is done here.
fn desk_of<'a>(graph: &Graph<'a>, opts: &'a Options, until: Instant) -> Desk<'a> {
    match opts.beside.as_ref().filter(|beside| beside.root() == graph.root) {
        Some(beside) => Desk::Beside(beside),
        None => Desk::Here {
            store: graph.store,
            root: graph.root,
            until,
        },
    }
}

/// The schema of `graph` as it is now, when it is there by `until`.
pub(super) fn schema_of(graph: &Graph, opts: &Options, until: Instant) -> Option<Arc<Schema>> {
    let run = argus_retrieve::finished_run(graph.store).ok().flatten()?;
    let read = desk_of(graph, opts, until).schema(&run.id, opts.read_schema, until)?;
    read.schema.as_ref().clone().ok().filter(|_| read.run == run.id)
}

impl Kept {
    fn take_edits(&mut self, new: &[Edit]) {
        if new.is_empty() {
            return;
        }
        let edits = Arc::make_mut(&mut self.edits);
        edits.extend(new.iter().filter(|e| !e.text.is_empty()).cloned());
        let extra = edits.len().saturating_sub(EDITS_KEPT);
        edits.drain(..extra);
        // Which functions a patch added can be told from its lines; which ones
        // a program wrote into a file cannot.
        let patches = new.iter().filter(|e| e.is_patch());
        let files = patches.flat_map(|e| e.files().into_iter().map(|f| in_folder(e, &f)));
        Arc::make_mut(&mut self.changed).extend(files);
    }

    fn remember(&mut self, ready: &Ready, sent: bool) {
        Arc::make_mut(&mut self.met).extend(ready.things.iter().map(|t| t.about.clone()));
        Arc::make_mut(&mut self.told).push(Told {
            kind: ready.kind,
            sent,
            tokens: ready.tokens as u64,
            things: ready.things.clone(),
        });
    }
}

/// `file` as an edit writes it, from the folder the edit ran in.
fn in_folder(edit: &Edit, file: &str) -> String {
    match &edit.workdir {
        Some(dir) if !file.starts_with('/') => format!("{}/{file}", dir.trim_end_matches('/')),
        _ => file.to_string(),
    }
}

/// No more notes of this kind in the conversation: those that went out count
/// for every kind, those that did not for the other setting only, or the
/// shadow of one would silence the other.
fn is_full(kind: Kind, opts: &Options, around: &Around, told: &[Told]) -> bool {
    let in_ledger = around.stored.iter().filter(|n| !n.about.is_empty()).count();
    let sent = told.iter().filter(|t| t.sent).count().max(in_ledger);
    let unsent = told.iter().filter(|t| !t.sent && t.kind.test() == kind.test()).count();
    let so_far = if kind.is_sent(opts) { sent } else { unsent };
    so_far >= NOTES_AT_MOST
}

/// The model had the place in front of it, as far as `work` says. A file that
/// was read whole, or only changed, has no ranges.
fn had_read(work: &Work, place: &Place) -> bool {
    let file = work.index.get(&place.file).and_then(|i| work.files.get(*i));
    file.is_some_and(|f| f.ranges.is_empty() || f.ranges.iter().any(|(a, b)| (*a..=*b).contains(&place.line)))
}

/// A note with its frame, and its tokens; `None` when it is too long.
fn fitting(marker: Marker, body: &str) -> Option<(String, usize)> {
    let tag = marker.context_tag();
    let text = format!("<{tag}>\n{LINE_INTRO} {}\n</{tag}>", without_context_tags(body));
    let tokens = count(&text);
    (tokens <= NOTE_TOKENS).then_some((text, tokens))
}

/// A name or a path of the project in one short line.
fn plain(name: &str) -> String {
    near_tables::one_line(name).chars().take(NAME_CHARS).collect()
}

// ---------------------------------------------------------------------------
// The old tables closest to a new one
// ---------------------------------------------------------------------------

/// A table that an edit of this conversation added.
struct NewTable {
    table: Table,
    /// The file of the edit, from the root of the project.
    file: String,
    /// The closest old ones, at most as many as are named.
    near: Vec<Table>,
    score: f64,
    /// Something of the database could not be read: an old table may be gone.
    in_part: bool,
}

/// Runs whose schema a conversation keeps waiting for.
const ASKED_AT_MOST: usize = 8;

/// Takes the newest schema that was read since the last one the conversation
/// took (the one of `run` is asked for, and waited for until `until`), and
/// returns the tables it has that the last one did not have, when an edit of
/// the conversation wrote them, and whether they came too late to be told.
fn take_tables(desk: &Desk, run: &str, opts: &Options, until: Instant, b: &mut Behind) -> (Vec<NewTable>, bool) {
    if b.kept.schema_run.as_deref() == Some(run) {
        return (Vec::new(), false);
    }
    let asked = Instant::now();
    if !b.kept.schema_asked.iter().any(|(of, _)| of == run) {
        b.kept.schema_asked.push((run.to_string(), asked));
        let extra = b.kept.schema_asked.len().saturating_sub(ASKED_AT_MOST);
        b.kept.schema_asked.drain(..extra);
    }
    let read = desk.schema(run, opts.read_schema, until);
    b.counts.tables.waited(asked);
    let Some(ReadSchema {
        run,
        schema,
        took,
        done,
    }) = read
    else {
        return (Vec::new(), false);
    };
    if b.kept.schema_run.as_ref() == Some(&run) {
        return (Vec::new(), false);
    }
    // Whether the request that first asked for it could have had it in its
    // time. One that does not wait for it decides the same. A schema that was
    // there before it was asked for was there in time.
    let first = b.kept.schema_asked.iter().position(|(of, _)| *of == run);
    let late = first.is_some_and(|at| done > b.kept.schema_asked[at].1 + opts.note_time);
    if let Some(at) = first {
        b.kept.schema_asked.drain(..=at);
    }
    b.kept.schema_run = Some(run);
    b.counts.tables.looked(took);
    let after = match &*schema {
        Ok(after) => after.clone(),
        Err(_) => {
            b.counts.tables.say_nothing("failed", 1);
            return (Vec::new(), false);
        }
    };
    let new = read_tables(after, b);
    check_tables(&mut b.kept);
    (new, late)
}

/// The tables of the schema `after` that the last one did not have, when an
/// edit of the conversation wrote them.
fn read_tables(after: Arc<Schema>, b: &mut Behind) -> Vec<NewTable> {
    let counts = &mut b.counts.tables;
    let mut seen = near_tables::names(&after);
    let mut new = Vec::new();
    // Without an earlier schema nothing says which table is new.
    if let Some(before) = &b.kept.tables {
        for added in near_tables::added(&before.seen, &before.schema, &after) {
            counts.found += 1;
            let why = match (&added.renamed_from, written_by(&b.kept.edits, added.table)) {
                (Some(_), _) => "renamed",
                (None, None) => "not_in_an_edit",
                // Its columns are not all known, so neither is what is close.
                (None, Some(_)) if is_read_in_part(added.database, added.table) => "unread",
                (None, Some(file)) => {
                    let old = near_tables::old_tables(&before.seen, &after, &added);
                    let near = near_tables::closest(added.table, &old);
                    if let Some(first) = near.first() {
                        new.push(NewTable {
                            table: added.table.clone(),
                            file: file.to_string(),
                            score: first.score(),
                            near: near.iter().take(SHAPES_OF_ONE[0].0).map(|n| n.table.clone()).collect(),
                            in_part: !added.database.unread.is_empty(),
                        });
                        continue;
                    }
                    if old.is_empty() {
                        "no_table_before"
                    } else {
                        "nothing_near"
                    }
                }
            };
            counts.say_nothing(why, 1);
        }
        seen.extend(before.seen.iter().cloned());
    }
    b.kept.tables = Some(Arc::new(Tables { seen, schema: after }));
    new.sort_by(|x, y| {
        y.score
            .total_cmp(&x.score)
            .then_with(|| x.table.name.cmp(&y.table.name))
    });
    new
}

/// Something in a file that describes `table` could not be read: the file may
/// be broken, or only half written.
fn is_read_in_part(database: &Database, table: &Table) -> bool {
    let mut unread = database.unread.iter().map(|p| &p.file);
    unread.any(|file| *file == table.place.file || table.models.iter().any(|m| m.file == *file))
}

/// The file of `table` that one of `edits` wrote it into: the edit names the
/// file, and the table or its class stands in what it wrote.
fn written_by<'a>(edits: &[Edit], table: &'a Table) -> Option<&'a str> {
    let places = || [&table.place].into_iter().chain(&table.models).chain(&table.changes);
    let classes = places().map(|p| p.what.as_str());
    let names: Vec<&str> = [last_part(&table.name)].into_iter().chain(classes).collect();
    let files: BTreeSet<&str> = places().map(|p| p.file.as_str()).collect();
    // The file the table is created in, when the edit has it among others.
    let files = [table.place.file.as_str()].into_iter().chain(files);
    let by = |edit: &Edit, file: &str| edit.names_file(file) && names.iter().any(|name| edit.wrote(name));
    files.into_iter().find(|file| edits.iter().any(|edit| by(edit, file)))
}

fn about_table(table: &Table) -> String {
    format!("table:{}", compared(&table.name))
}

/// The columns of a table, to tell later whether they are still the same.
fn columns_hash(table: &Table) -> String {
    let columns: BTreeSet<String> = table.columns.iter().map(|c| c.name.to_lowercase()).collect();
    let columns: Vec<String> = columns.into_iter().collect();
    content_hash(columns.join("\n").as_bytes())[..12].to_string()
}

fn tell_tables(new: &[NewTable], work: &Work, marker: Marker, full: bool, counts: &mut NoteCounts) -> Option<Ready> {
    if full || new.is_empty() {
        counts.say_nothing("limit", new.len());
        return None;
    }
    let told = new.len().min(THINGS_AT_MOST);
    let two = SHAPES_OF_TWO.iter().filter(|_| told == THINGS_AT_MOST);
    let shapes = two
        .map(|shape| (THINGS_AT_MOST, shape))
        .chain(SHAPES_OF_ONE.iter().map(|shape| (1, shape)));
    let fits = shapes
        .filter_map(|(things, (lines, columns))| {
            let (text, tokens) = fitting(marker, &tables_text(&new[..things], *lines, *columns))?;
            Some((things, *lines, text, tokens))
        })
        .next();
    let Some((things, lines, text, tokens)) = fits else {
        counts.say_nothing("too_long", new.len());
        return None;
    };
    counts.say_nothing("too_many", new.len() - things);
    let things = new[..things].iter().map(|one| {
        let named = &one.near[..one.near.len().min(lines)];
        Thing {
            about: about_table(&one.table),
            new: one.table.name.clone(),
            old: named
                .iter()
                .map(|t| Old {
                    name: t.name.clone(),
                    columns: columns_hash(t),
                })
                .collect(),
            had_read: named.iter().any(|t| had_read(work, &t.place)),
            ..Thing::default()
        }
    });
    Some(Ready {
        kind: Kind::Tables,
        text,
        tokens,
        things: things.collect(),
    })
}

/// What the order of the tables says and no more: these are the closest, not
/// that one of them holds the same.
fn tables_text(new: &[NewTable], lines: usize, columns: usize) -> String {
    let mut out = String::new();
    let mut named = 0;
    for one in new {
        let near = &one.near[..one.near.len().min(lines)];
        named += near.len();
        let adds = if one.table.certain { "adds" } else { "seems to add" };
        let tables = if near.len() == 1 { "table" } else { "tables" };
        let in_part = if one.in_part {
            ", as far as the schema could be read"
        } else {
            ""
        };
        out.push_str(&format!(
            "The edit of {} {adds} the table {}. The existing {tables} closest to it, by name and columns{in_part}:\n",
            plain(&one.file),
            plain(&one.table.name)
        ));
        for table in near {
            out.push_str(&near_tables::table_line(table, columns));
            out.push('\n');
        }
    }
    let which = if named == 1 { "it" } else { "one of them" };
    out.push_str(&format!(
        "If {which} already holds this, extend it (a column, a kind) and take the new table out. If not, go on."
    ));
    out
}

// ---------------------------------------------------------------------------
// The names of all tables
// ---------------------------------------------------------------------------

fn about_names(database: &Database) -> String {
    format!("names:{}", database.id())
}

/// The names of all tables of `database`, unless all of them were in front of
/// the model already.
fn tell_names(database: &Database, work: &Work, marker: Marker, full: bool, b: &mut Behind) -> Option<Ready> {
    let started = Instant::now();
    let counts = &mut b.counts.names;
    counts.found += 1;
    Arc::make_mut(&mut b.kept.met).insert(about_names(database));
    let ready = if database.tables.iter().all(|t| had_read(work, &t.place)) {
        Err("all_read")
    } else if full {
        Err("limit")
    } else {
        names_text(database, marker).ok_or("too_long")
    };
    counts.looked(started.elapsed());
    match ready {
        Ok((text, tokens)) => Some(Ready {
            kind: Kind::Names,
            text,
            tokens,
            things: vec![Thing {
                about: about_names(database),
                ..Thing::default()
            }],
        }),
        Err(why) => {
            counts.say_nothing(why, 1);
            None
        }
    }
}

/// The files a database is read from; for one of classes these are the classes.
fn files_of(database: &Database) -> impl Iterator<Item = &String> {
    let of_classes = database.source == SchemaSource::Model;
    database.tables.iter().flat_map(move |t| {
        let classes = t.models.iter().filter(move |_| of_classes);
        [&t.place].into_iter().chain(&t.changes).chain(classes).map(|p| &p.file)
    })
}

fn names_text(database: &Database, marker: Marker) -> Option<(String, usize)> {
    let names = |certain: bool| -> Vec<String> {
        let tables = database.tables.iter().filter(|t| t.certain == certain);
        let names: BTreeSet<String> = tables.map(|t| plain(&t.name)).collect();
        names.into_iter().collect()
    };
    let (certain, perhaps) = (names(true), names(false));
    let described = match database.source {
        SchemaSource::Migration => "as the migrations leave them",
        SchemaSource::Snapshot => "as its schema file describes them",
        SchemaSource::Model => "as the classes in the code describe them",
    };
    let in_part = if database.unread.is_empty() {
        ""
    } else {
        ", as far as they could be read"
    };
    let which = match database.name.as_str() {
        "" => "The database of this project".to_string(),
        folder => format!("The database of {}", plain(folder)),
    };
    let list = |names: &[String], most: usize| {
        let mut text = names[..names.len().min(most)].join(", ");
        if names.len() > most {
            text.push_str(&format!(" +{} more", names.len() - most));
        }
        text
    };
    let tables = if certain.len() == 1 { "table" } else { "tables" };
    // Fewer names for long ones, but never so few that they say nothing.
    (1..=NAMES_AT_MOST / 5).rev().map(|fives| fives * 5).find_map(|most| {
        let mut body = format!(
            "{which} has {} {tables}, {described}{in_part}: {}.",
            certain.len(),
            list(&certain, most)
        );
        if !perhaps.is_empty() {
            body.push_str(&format!(" Not certain: {}.", list(&perhaps, most)));
        }
        body.push_str(" The columns of one: `argus schema <table>`.");
        fitting(marker, &body)
    })
}

// ---------------------------------------------------------------------------
// Functions with the same code
// ---------------------------------------------------------------------------

/// The same for both orders of a pair.
fn about_pair(same: &Same) -> String {
    let (a, b) = (&same.new.id, &same.old.id);
    format!("same:{}|{}", a.min(b), a.max(b))
}

/// What the comparison of some files gave, as it was worked out.
enum Compared {
    /// Every file was left out: of another checkout, or ignored by git.
    Nothing,
    /// There was not the time for it; it is asked again.
    Late,
    Failed,
    /// The pairs, each with the telling lines of both functions as they were
    /// on disk then.
    Found(Vec<Found>),
}

struct Found {
    same: Same,
    new_lines: Option<BTreeSet<String>>,
    old_lines: Option<BTreeSet<String>>,
}

/// Compares the functions of the files that patches changed with all others,
/// and keeps what was written twice until it is told. The comparison is asked
/// of `desk`; until its answer is there, the files wait for the next request.
fn compare_functions(
    desk: &Desk,
    run: &str,
    root: &Path,
    cwd: Option<&str>,
    opts: &Options,
    until: Instant,
    b: &mut Behind,
) {
    let changed = std::mem::take(&mut b.kept.changed);
    let mut places = Places::new(Some(root), cwd);
    let home = places.dir(None, &[]);
    let files: BTreeSet<String> = changed.iter().filter_map(|f| places.file(&home, f)).collect();
    if files.is_empty() {
        b.kept.tries = 0;
        b.kept.asked = false;
        return;
    }
    let files: Vec<String> = files.into_iter().collect();
    // Each try is a question of its own: one that had no time is asked again.
    let key = format!("same\0{}\0{}", b.kept.tries, files.join("\0"));
    let find = opts.same_code.find;
    let asked = Instant::now();
    let answer = desk.answer(Lane::Functions, run, &key, until, move |store, root, until| {
        compare(find, store, root, files, until)
    });
    let counts = &mut b.counts.same;
    counts.waited(asked);
    let Some((compared, took)) = answer else {
        b.kept.changed = changed;
        b.kept.asked = true;
        return;
    };
    b.kept.asked = false;
    if matches!(*compared, Compared::Nothing) {
        b.kept.tries = 0;
        return;
    }
    counts.looked(took);
    b.kept.tries += 1;
    let found = match &*compared {
        Compared::Late if b.kept.tries < TRIES_AT_MOST => {
            b.kept.changed = changed;
            return;
        }
        Compared::Found(found) => Ok(found),
        Compared::Late | Compared::Nothing => Err("slow"),
        Compared::Failed => Err("failed"),
    };
    b.kept.tries = 0;
    match found {
        Ok(found) => found.iter().for_each(|one| keep_pair(one, run, &mut b.kept, counts)),
        Err(why) => counts.say_nothing(why, 1),
    }
}

/// The comparison itself, where `desk` does it.
fn compare(find: FindSame, store: &dyn GraphStore, root: &Path, files: Vec<String>, until: Instant) -> Compared {
    // A file of a worktree inside the checkout, or one that git ignores, is not
    // of this graph: the copy it was made from would be found as its twin.
    let files: Vec<String> = files
        .into_iter()
        .filter(|f| !argus_index::is_left_out(root, f))
        .collect();
    if files.is_empty() {
        return Compared::Nothing;
    }
    let options = SameOptions {
        until,
        at_least: ALIKE_FROM,
    };
    match find(store, root, &files, &options) {
        Ok(Some(pairs)) => Compared::Found(
            pairs
                .into_iter()
                .map(|same| Found {
                    new_lines: lines_of(root, &same.new),
                    old_lines: lines_of(root, &same.old),
                    same,
                })
                .collect(),
        ),
        Ok(None) => Compared::Late,
        Err(_) => Compared::Failed,
    }
}

/// The telling lines of a function as its file has them; `None` when the
/// file cannot be read, or the lines do not name the function.
fn lines_of(root: &Path, function: &NodeRec) -> Option<BTreeSet<String>> {
    let text = String::from_utf8(read_inside(root, &function.file_path).ok()?).ok()?;
    let before = usize::try_from(function.start_line - 1).unwrap_or(0);
    let length = usize::try_from(function.end_line - function.start_line + 1).unwrap_or(0);
    let lines: BTreeSet<String> = text
        .lines()
        .skip(before)
        .take(length)
        .filter_map(telling)
        .map(str::to_string)
        .collect();
    lines.iter().any(|line| has_word(line, &function.name)).then_some(lines)
}

/// A pair that was found waits until it is told. It can be found more than once:
/// from both sides when both are new, and again with every change of its files,
/// then with the lines of today.
fn keep_pair(found: &Found, run: &str, kept: &mut Kept, counts: &mut NoteCounts) {
    let same = found.same.clone();
    let about = about_pair(&same);
    let is_this = |thing: &Thing| thing.about == about;
    if kept.told.iter().flat_map(|t| &t.things).any(is_this) {
        return;
    }
    let is_same = same.level() == Level::Same;
    let first = Arc::make_mut(&mut kept.met).insert(about.clone());
    counts.found += u64::from(first);
    let run = run.to_string();
    let waiting = Arc::make_mut(&mut kept.waiting);
    if let Some(at) = waiting.iter().position(|w| about_pair(&w.same) == about) {
        let before = waiting.remove(at).same;
        if is_same && before.new.id == same.new.id {
            waiting.insert(at, Waiting { same, run });
        } else if is_same {
            let (new, old) = (same.old, same.new);
            let same = Same { new, old, ..before };
            waiting.insert(at, Waiting { same, run });
        } else {
            counts.say_nothing("gone_before_told", 1);
        }
    } else if is_same && added_by(&kept.edits, &same.new, found.new_lines.as_ref()) {
        if added_by(&kept.edits, &same.old, found.old_lines.as_ref()) {
            Arc::make_mut(&mut kept.both_new).insert(about);
        }
        waiting.push(Waiting { same, run });
    } else if first {
        counts.say_nothing(if is_same { "not_in_an_edit" } else { "only_alike" }, 1);
    }
}

/// Patches of the conversation wrote every line of the function, and none of
/// its lines stood in a file before them: a function that was there before, or
/// was only moved, renamed or changed, is not a new one. A patch shows what
/// was there as its lines with `-` and as those around a change. `lines`: the
/// telling lines of the function ([`lines_of`]).
fn added_by(edits: &[Edit], function: &NodeRec, lines: Option<&BTreeSet<String>>) -> bool {
    let Some(lines) = lines else {
        return false;
    };
    let mut written: BTreeSet<&str> = BTreeSet::new();
    let mut in_its_file: BTreeSet<&str> = BTreeSet::new();
    for edit in edits.iter().filter(|e| e.is_patch()) {
        let of_its_file = edit.names_file(&function.file_path);
        for line in edit.text.lines() {
            let (sign, rest) = line.split_at(line.chars().next().map_or(0, char::len_utf8));
            let Some(line) = telling(rest).filter(|l| lines.contains(*l)) else {
                continue;
            };
            match sign {
                "+" if of_its_file => {
                    written.insert(line);
                    in_its_file.insert(line);
                }
                "+" => {
                    written.insert(line);
                }
                // A line that no patch had written before was there: in its
                // file, or in the one it was moved from.
                "-" if !written.contains(line) => return false,
                " " if of_its_file && !written.contains(line) => return false,
                _ => {}
            }
        }
    }
    lines.iter().all(|line| in_its_file.contains(line.as_str()))
}

/// A line of code without the space around it, when it says more than a
/// bracket: `}` stands in every function.
pub(super) fn telling(line: &str) -> Option<&str> {
    let line = line.trim();
    line.contains(|c: char| c.is_alphanumeric()).then_some(line)
}

#[allow(clippy::too_many_arguments)]
fn tell_functions(
    desk: &Desk,
    run: &str,
    opts: &Options,
    work: &Work,
    marker: Marker,
    full: bool,
    until: Instant,
    b: &mut Behind,
) -> Option<Ready> {
    if b.kept.waiting.is_empty() {
        return None;
    }
    let counts = &mut b.counts.same;
    // A pair found in the files of this run is as they are; one of an earlier
    // run is looked at again, and waits for that.
    let (of_now, earlier): (Vec<&Waiting>, Vec<&Waiting>) = b.kept.waiting.iter().partition(|w| w.run == run);
    let mut there: Vec<Same> = of_now.into_iter().map(|w| w.same.clone()).collect();
    let mut gone = 0;
    if !earlier.is_empty() {
        let pairs: Vec<Same> = earlier.iter().map(|w| w.same.clone()).collect();
        let key = pairs
            .iter()
            .map(|same| format!("{}@{}:{}", about_pair(same), same.new.start_line, same.old.start_line));
        let key = format!("now\0{}", key.collect::<Vec<_>>().join("\0"));
        let now = opts.same_code.now;
        let asked = Instant::now();
        let answer = desk.answer(Lane::Functions, run, &key, until, move |_, root, _| {
            pairs.iter().map(|same| now(root, same)).collect::<Vec<Option<Same>>>()
        });
        counts.waited(asked);
        let (checked, _) = answer?;
        gone = checked.iter().filter(|same| same.is_none()).count();
        there.extend(checked.iter().flatten().cloned());
    }
    b.kept.waiting = Arc::default();
    counts.say_nothing("gone_before_told", gone);
    if full {
        counts.say_nothing("limit", there.len());
        return None;
    }
    // One sentence says what to do about all of a note: those it does not fit
    // are told next time. Of two that are both new neither is the old one.
    let both_new = b.kept.both_new.clone();
    let is_new = |same: &Same| both_new.contains(&about_pair(same));
    let use_old = |same: &Same| same.old_is_reachable && !is_new(same);
    let reachable = use_old(there.first()?);
    let (mut now, mut later): (Vec<Same>, Vec<Same>) = there.drain(..).partition(|same| use_old(same) == reachable);
    later.extend(now.drain(now.len().min(THINGS_AT_MOST)..));
    let mut fits = None;
    while !now.is_empty() && fits.is_none() {
        fits = fitting(marker, &functions_text(&now, reachable, &is_new));
        if fits.is_none() && now.len() > 1 {
            later.extend(now.pop());
        } else if fits.is_none() {
            now.clear();
            counts.say_nothing("too_long", 1);
        }
    }
    let later = later.into_iter().map(|same| Waiting {
        same,
        run: run.to_string(),
    });
    b.kept.waiting = Arc::new(later.collect());
    let (text, tokens) = fits?;
    let things = now.iter().map(|same| Thing {
        about: about_pair(same),
        new: same.new.id.clone(),
        old: vec![Old {
            name: same.old.id.clone(),
            columns: String::new(),
        }],
        had_read: had_read(work, &place_of(&same.old)),
        ..Thing::default()
    });
    Some(Ready {
        kind: Kind::Same,
        text,
        tokens,
        things: things.collect(),
    })
}

fn place_of(function: &NodeRec) -> Place {
    Place {
        file: function.file_path.clone(),
        line: function.start_line,
        what: String::new(),
    }
}

fn functions_text(found: &[Same], reachable: bool, is_new: &dyn Fn(&Same) -> bool) -> String {
    let mut out = "The tree as it is now has the same code twice:\n".to_string();
    for same in found {
        let at = |f: &NodeRec| format!("{}:{}-{}", plain(&f.file_path), f.start_line, f.end_line);
        let used = match same.old_used_by_files {
            _ if is_new(same) => ", also new".to_string(),
            0 => String::new(),
            1 => ", used by 1 file".to_string(),
            n => format!(", used by {n} files"),
        };
        out.push_str(&format!(
            "- {} ({}, new) is the same code as {} ({}{used}).\n",
            plain(&same.new.name),
            at(&same.new),
            plain(&same.old.name),
            at(&same.old)
        ));
    }
    out.push_str(if reachable {
        "Use the old one and take the new one out, unless the two must be able to change separately. If so, say it in one line."
    } else {
        "If both can share it, put it in one place and use it from both, unless the two must be able to change separately. If so, say it in one line."
    });
    out
}

// ---------------------------------------------------------------------------
// What came of it
// ---------------------------------------------------------------------------

/// Looks again at the tables a note was about, sent or not, in the schema that
/// was just taken.
fn check_tables(kept: &mut Kept) {
    let Some(tables) = kept.tables.clone().filter(|_| !kept.told.is_empty()) else {
        return;
    };
    // One name can stand for two: a class, and the migration it has.
    let mut now: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for table in tables.schema.databases.iter().flat_map(|d| &d.tables) {
        now.entry(compared(&table.name)).or_default().push(columns_hash(table));
    }
    for thing in things_of(Arc::make_mut(&mut kept.told).as_mut_slice(), Kind::Tables) {
        thing.new_gone = !now.contains_key(&compared(&thing.new));
        thing.old_changed = thing.old.iter().any(|old| {
            let columns = now.get(&compared(&old.name));
            columns.is_some_and(|columns| !columns.contains(&old.columns))
        });
    }
}

/// What the graph of `run` says of the functions a note was about, sent or
/// not: whether they are there, and what they call. Nothing waits for it; it
/// is taken once it is there.
fn look_up_told(desk: &Desk, run: &str, kept: &mut Kept) {
    if kept.checked.as_deref() == Some(run) {
        return;
    }
    let new: Vec<String> = kept
        .told
        .iter()
        .filter(|t| t.kind == Kind::Same)
        .flat_map(|t| &t.things)
        .map(|t| t.new.clone())
        .collect();
    if new.is_empty() {
        kept.checked = Some(run.to_string());
        return;
    }
    let key = format!("told\0{}", new.join("\0"));
    let answer = desk.answer(Lane::Functions, run, &key, Instant::now(), move |store, _, _| {
        let there = store.nodes(&new).ok()?;
        let calls = store.edges(&new, &[EdgeType::Calls], Direction::Out).ok()?;
        let there: BTreeSet<String> = there.into_iter().map(|n| n.id).collect();
        Some((there, calls.into_iter().map(|e| (e.from, e.to)).collect::<Vec<_>>()))
    });
    let Some((found, _)) = answer else {
        return;
    };
    kept.checked = Some(run.to_string());
    let Some((there, calls)) = &*found else {
        return;
    };
    for thing in things_of(Arc::make_mut(&mut kept.told).as_mut_slice(), Kind::Same) {
        thing.new_gone = !there.contains(&thing.new);
        thing.calls_old = calls
            .iter()
            .any(|(from, to)| *from == thing.new && thing.old.iter().any(|old| old.name == *to));
    }
}

fn things_of(told: &mut [Told], kind: Kind) -> impl Iterator<Item = &mut Thing> {
    told.iter_mut()
        .filter(move |t| t.kind == kind)
        .flat_map(|t| &mut t.things)
}

// ---------------------------------------------------------------------------
// In words
// ---------------------------------------------------------------------------

/// What became of the things that notes of one kind were about.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Outcome {
    pub things: u64,
    pub had_read: u64,
    pub new_gone: u64,
    pub calls_old: u64,
    pub old_changed: u64,
}

impl Outcome {
    fn add(&mut self, thing: &Thing) {
        self.things += 1;
        self.had_read += u64::from(thing.had_read);
        self.new_gone += u64::from(thing.new_gone);
        self.calls_old += u64::from(thing.calls_old);
        self.old_changed += u64::from(thing.old_changed);
    }
}

/// The outcomes of one kind, with the note and without it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
pub struct Outcomes {
    pub sent: Outcome,
    pub not_sent: Outcome,
}

impl Outcomes {
    /// Adds what came of the notes of `kind` in one conversation.
    pub fn add(&mut self, told: &[Told], kind: Kind) {
        for note in told.iter().filter(|t| t.kind == kind) {
            let side = if note.sent { &mut self.sent } else { &mut self.not_sent };
            note.things.iter().for_each(|thing| side.add(thing));
        }
    }
}

/// The reasons for silence as the page and the report name them.
const REASONS: [(&str, &str); 14] = [
    ("nothing_near", "no old table close to it"),
    ("no_table_before", "no table before it"),
    ("renamed", "an old table with another name"),
    ("not_in_an_edit", "not written by a patch or command of Codex"),
    ("unread", "its file could not be read whole"),
    ("only_alike", "alike, but not the same"),
    ("gone_before_told", "moved or taken out again before it was told"),
    ("all_read", "all tables were read already"),
    ("too_many", "more than two at once"),
    ("too_long", "more than 220 tokens"),
    ("limit", "three notes in the conversation already"),
    ("no_place", "no tool output to stand behind"),
    ("slow", "not ready in time"),
    ("failed", "the code graph could not be read"),
];

/// "3 new tables", "1 new table".
fn number(n: u64, one: &str, more: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { more })
}

fn share_of(sum: u64, n: u64) -> u64 {
    sum.checked_div(n).unwrap_or(0)
}

/// What went out and what would have.
fn notes_in_words(counts: &NoteCounts) -> String {
    let notes = |n: u64, tokens: u64| {
        let of = format!("of {} tokens", share_of(tokens, n));
        match n {
            1 => format!("1 note {of}"),
            n => format!("{n} notes {of} on average"),
        }
    };
    let sent = notes(counts.added, counts.tokens);
    let would = notes(counts.would_add, counts.tokens_would_add);
    match (counts.added, counts.would_add) {
        (0, 0) => "no note was worth it".to_string(),
        (0, _) => format!("{would} would have gone out. Nothing was sent"),
        (_, 0) => format!("{sent} went out"),
        _ => format!("{sent} went out, {would} would have"),
    }
}

fn silence_in_words(counts: &NoteCounts) -> Option<String> {
    let mut silent: Vec<(&String, &u64)> = counts.silent.iter().collect();
    silent.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    let word = |key: &str| {
        let known = REASONS.iter().find(|(k, _)| *k == key);
        known.map_or(key.to_string(), |(_, words)| words.to_string())
    };
    let silent: Vec<String> = silent.iter().map(|(key, n)| format!("{} {n}", word(key))).collect();
    (!silent.is_empty()).then(|| format!("Nothing was said about the others: {}.", silent.join(", ")))
}

fn time_in_words(counts: &NoteCounts) -> Option<String> {
    let milliseconds = |micro: u64| format!("{:.1} ms", micro as f64 / 1000.0);
    (counts.looks > 0).then(|| {
        format!(
            "Looking took {} on average, {} at most. A request waited {} at most.",
            milliseconds(share_of(counts.microseconds, counts.looks)),
            milliseconds(counts.slowest_microseconds),
            milliseconds(counts.slowest_wait_microseconds)
        )
    })
}

/// What is known about the effect, and what is not.
fn outcomes_in_words(outcomes: &Outcomes, say: impl Fn(&Outcome) -> String) -> Option<String> {
    let sides = [("With the note", &outcomes.sent), ("Without it", &outcomes.not_sent)];
    let known: Vec<String> = sides
        .iter()
        .filter(|(_, o)| o.things > 0)
        .map(|(side, o)| format!("{side}: {}.", say(o)))
        .collect();
    (!known.is_empty()).then(|| {
        format!(
            "{} This says what the code looked like at the last request, not why.",
            known.join(" ")
        )
    })
}

fn no_count_yet(mode: Trial, packs: bool) -> Option<String> {
    match mode {
        Trial::Off => Some("Off: nothing is worked out.".to_string()),
        _ if !packs => Some("Not sent: \"Add graph context\" is off.".to_string()),
        _ => None,
    }
}

/// The counters of the notes about tables in words, for the page and the report.
pub fn tables_in_words(counts: &BehindCounts, outcomes: &Outcomes, mode: Trial, packs: bool) -> (String, String) {
    let (tables, names) = (&counts.tables, &counts.names);
    let head = no_count_yet(mode, packs).unwrap_or_else(|| match tables.found {
        0 => "No new table yet.".to_string(),
        n => {
            let found = number(n, "new table", "new tables");
            format!("{found}; {}.", notes_in_words(tables))
        }
    });
    let outcome = |o: &Outcome| {
        format!(
            "of {}, {} gone again, {} where an old table was changed instead or as well, {} where Codex had read one of the old ones",
            number(o.things, "new table", "new tables"),
            o.new_gone,
            o.old_changed,
            o.had_read
        )
    };
    let all_names = (names.found > 0).then(|| {
        let found = number(names.found, "first look", "first looks");
        let silent = silence_in_words(names).map_or(String::new(), |s| format!(" {s}"));
        format!(
            "All table names at {found} at a file of the database: {}.{silent}",
            notes_in_words(names)
        )
    });
    let detail = [
        outcomes_in_words(outcomes, outcome),
        silence_in_words(tables),
        all_names,
        time_in_words(tables),
    ];
    (head, detail.into_iter().flatten().collect::<Vec<_>>().join(" "))
}

/// The counters of the notes about code that was written twice.
pub fn same_in_words(counts: &NoteCounts, outcomes: &Outcomes, mode: Trial, packs: bool) -> (String, String) {
    let head = no_count_yet(mode, packs).unwrap_or_else(|| match counts.found {
        0 => "No function like an old one yet.".to_string(),
        n => {
            let found = number(n, "new function like an old one", "new functions like an old one");
            format!("{found}; {}.", notes_in_words(counts))
        }
    });
    let outcome = |o: &Outcome| {
        format!(
            "of {}, {} gone again, {} that call the old one, {} where Codex had read the old one",
            number(o.things, "new function", "new functions"),
            o.new_gone,
            o.calls_old,
            o.had_read
        )
    };
    let detail = [
        outcomes_in_words(outcomes, outcome),
        silence_in_words(counts),
        time_in_words(counts),
    ];
    (head, detail.into_iter().flatten().collect::<Vec<_>>().join(" "))
}
