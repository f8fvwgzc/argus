//! Questions about the code, answered from the graph alone: no model, no
//! guess, the same bytes for the same graph and question.
//!
//! A question is taken only when it fits one of the fixed [`forms`]. Every
//! answer says what is certain (read from the source), what may be (matched by
//! a name alone) and what is not known, in groups of their own. What follows
//! from several edges carries its chain, and the chain is looked up again
//! before it is shown ([`crate::ontology::check`]). About three calls in ten
//! have a target the graph does not know, so an answer never says that nothing
//! calls a thing: it says that the graph knows no caller, how many calls carry
//! the name, and which lines of the source name it without a link.

mod answers;
mod calls;
mod covers;
mod data;
pub mod forms;
mod impact;
mod links;
mod present;
mod services;
mod source;
mod text;
mod things;
mod uses;
mod way;

pub use forms::{Form, EXAMPLES};
pub use text::render_answer;

use crate::names::{display_name, meanings};
use crate::ontology::{check_all, explore, relation, Bounds, Certainty, Derived, Explored, Given, Rule, Stopped};
use answers::in_words;
use anyhow::Result;
use argus_core::schema::compared;
use argus_core::{kind, Direction, EdgeRec, NodeLabel, NodeRec};
use argus_store::GraphStore;
use forms::{Hint, Name};
use present::Present;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::time::{Duration, Instant};

// ---------------------------------------------------------------------------
// The answer
// ---------------------------------------------------------------------------

/// What [`ask`] gives. As JSON the two differ in `answered`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Answer {
    Given(Box<Found>),
    Refused(Refused),
}

/// `answered: true`.
///
/// When the name fits several things, `groups` is empty and `candidates` lists
/// them: ask again with the id of one as the target.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Found {
    pub answered: bool,
    pub form: Form,
    /// The question as it was understood.
    pub understood: String,
    /// One to three plain sentences. Names stand in back-ticks here, in
    /// `understood` and in `notes`.
    pub headline: String,
    pub groups: Vec<Group>,
    pub notes: Vec<String>,
    pub candidates: Vec<Candidate>,
    pub index: IndexState,
}

/// `answered: false`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Refused {
    pub answered: bool,
    /// Why, in plain words.
    pub reason: String,
    /// Questions that can be asked.
    pub forms: Vec<String>,
    /// Things with a similar name, when the name itself is not in the graph.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub candidates: Vec<Candidate>,
}

/// Rows of one kind and one certainty.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Group {
    pub title: String,
    pub certainty: Certainty,
    pub rows: Vec<Row>,
    /// Rows that were left out after these.
    pub more: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Row {
    /// The row in words: `create_order calls insert_order`.
    pub text: String,
    /// The thing the row is about, by its full name.
    pub name: String,
    /// The place to open: the call itself for a direct link, else where the
    /// thing is defined. Empty and 0 when there is none.
    pub path: String,
    pub line: i64,
    pub end_line: i64,
    /// How it is linked: `calls`, `reads`, `defined`, ...
    pub via: String,
    /// Each step of what was followed, when that is more than one link.
    pub chain: Vec<Step>,
    /// Id of the thing, to ask about it with `target`. Empty for a line of text.
    pub id: String,
}

/// One stored link of a chain.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub text: String,
    pub path: String,
    pub line: i64,
    pub certainty: Certainty,
}

/// One meaning of a name.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Candidate {
    /// What to send as `target`.
    pub id: String,
    pub name: String,
    /// `function`, `class`, `file`, `table`, `endpoint`, ...
    pub kind: String,
    pub path: String,
    pub line: i64,
}

/// What the answer was read from.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct IndexState {
    /// Commit that was checked out when the repository was indexed; empty
    /// outside a git repository.
    pub commit: String,
    pub files: usize,
    /// When it was last indexed, in seconds since 1970.
    pub at: i64,
    /// False when files have changed since, as far as the caller knows.
    pub fresh: bool,
}

#[derive(Debug, Clone)]
pub struct AskOptions {
    /// The id of the meaning that is asked about, from `candidates` or from a
    /// row. A question with two names takes two ids with a comma between them,
    /// in the order of the names. A target that does not fit is refused.
    pub target: Option<String>,
    /// The repository on disk. With it the text of the files is searched for
    /// uses the graph has no link for; without it the answer says that it was not.
    pub root: Option<PathBuf>,
    /// The graph is known to match the files.
    pub fresh: bool,
    /// The answer is cut short after this, and says so.
    pub time: Duration,
    /// Rows per group.
    pub rows: usize,
}

impl Default for AskOptions {
    fn default() -> Self {
        AskOptions {
            target: None,
            root: None,
            fresh: true,
            time: Duration::from_secs(2),
            rows: 40,
        }
    }
}

/// A refusal in words, with the questions that can be asked.
pub fn refused(reason: impl Into<String>) -> Answer {
    refused_with(reason, Vec::new())
}

fn refused_with(reason: impl Into<String>, candidates: Vec<Candidate>) -> Answer {
    Answer::Refused(Refused {
        answered: false,
        reason: reason.into(),
        forms: EXAMPLES.iter().map(|q| q.to_string()).collect(),
        candidates,
    })
}

/// Said of a graph that [`GraphStore::is_emptied`].
pub const EMPTIED: &str =
    "An older version of Argus made the code graph of this repository, and the update emptied it. \
     Run `argus index` in the folder to fill it again.";

/// Answer a question about the code in `store`.
pub fn ask(store: &dyn GraphStore, question: &str, opts: &AskOptions) -> Result<Answer> {
    let Some(asked) = forms::understand(question) else {
        return Ok(refused(
            "This question fits none of the fixed forms, so it is not answered: a guess would look like an answer. \
             Ask it in one of these forms, with one name for each thing.",
        ));
    };
    let wanted: Vec<String> = opts
        .target
        .iter()
        .flat_map(|t| t.split(','))
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .collect();
    if !wanted.is_empty() && wanted.len() != asked.names.len() {
        return Ok(refused(match asked.names.len() {
            0 => "This question names no thing, so it takes no target. Ask it again without one.".to_string(),
            1 => format!(
                "This question has one name, so its target is one id, and {} were sent.",
                wanted.len()
            ),
            _ => format!(
                "This question has two names, so its target is two ids with a comma between them, first the one for the \
                 first name; {} sent.",
                count_of(wanted.len(), "id was", "ids were")
            ),
        }));
    }
    let hashes: HashMap<String, String> = store
        .file_hashes()?
        .into_iter()
        .map(|(path, (_, hash))| (path, hash))
        .collect();
    if hashes.is_empty() {
        return Ok(refused(match store.is_emptied()? {
            true => EMPTIED,
            false => "This repository has no code graph yet: nothing is indexed.",
        }));
    }
    // A graph that is behind the files can hold what is there no more.
    let gone: HashSet<String> = match &opts.root {
        Some(root) if !opts.fresh && root.is_dir() => {
            hashes.keys().filter(|f| !root.join(f).is_file()).cloned().collect()
        }
        _ => HashSet::new(),
    };
    let present = Present {
        graph: store,
        gone: &gone,
    };
    let mut paths: Vec<String> = hashes.keys().filter(|f| !gone.contains(*f)).cloned().collect();
    paths.sort();
    if paths.is_empty() {
        return Ok(refused(
            "Every file of this repository is gone since it was indexed. Index it again to ask about it.",
        ));
    }
    let mut asking = Asking {
        store: if gone.is_empty() { store } else { &present },
        graph: store,
        opts,
        until: Instant::now() + opts.time,
        wanted,
        hashes: &hashes,
        gone: &gone,
        files: paths,
        notes: Vec::new(),
        stopped: false,
        others: Vec::new(),
        refuted: 0,
        steps: None,
        changed: BTreeSet::new(),
    };
    answers::answer(&mut asking, &asked)
}

// ---------------------------------------------------------------------------
// What every form needs
// ---------------------------------------------------------------------------

/// Said when the time or another bound ended the search.
const STOPPED_EARLY: &str = "The search stopped early, so this is not everything.";

/// One question while it is worked on.
struct Asking<'a> {
    /// What every form reads: the graph without the files that are gone.
    store: &'a dyn GraphStore,
    /// The graph as it was made.
    graph: &'a dyn GraphStore,
    opts: &'a AskOptions,
    until: Instant,
    /// The ids sent as the target: none, or one for each name of the question.
    wanted: Vec<String>,
    /// The hash of every file when it was indexed.
    hashes: &'a HashMap<String, String>,
    /// Indexed files that are not there any more.
    gone: &'a HashSet<String>,
    /// Every other indexed file, by path.
    files: Vec<String>,
    notes: Vec<String>,
    /// A bound ended some step early: the answer is not complete.
    stopped: bool,
    /// Other things of the same name that were not meant.
    others: Vec<NodeRec>,
    /// Derived facts whose proof did not hold when it was looked up again.
    refuted: usize,
    /// The shortest bound that cut a walk short.
    steps: Option<usize>,
    /// Files of listed rows that were changed since they were indexed.
    changed: BTreeSet<String>,
}

/// Databases with a table of one name that are listed with their ids.
const TABLES_TOLD_APART: usize = 6;

/// What a name was taken for.
struct Subject {
    node: NodeRec,
    /// The node and what belongs to it: the members of a class, the symbols of
    /// a file, the table of this name in every other database. Every one of them
    /// is asked about.
    parts: Vec<NodeRec>,
}

impl Subject {
    fn ids(&self) -> Vec<String> {
        self.parts.iter().map(|n| n.id.clone()).collect()
    }

    /// A class or a file: something with parts, whose own inside is not a use.
    fn is_whole(&self) -> bool {
        self.node.label == NodeLabel::File || holds_members(&self.node)
    }

    /// `` `create_order` `` for a sentence.
    fn name(&self) -> String {
        format!("`{}`", display_name(&self.node))
    }
}

/// What came of looking a name up.
enum Meant {
    One(Subject),
    /// The answer that has to be given instead: a choice, or nothing of that name.
    Instead(Answer),
}

fn holds_members(n: &NodeRec) -> bool {
    n.label == NodeLabel::Symbol && matches!(n.kind.as_str(), kind::CLASS | kind::INTERFACE | kind::TYPE | kind::ENUM)
}

/// What a node is, in one word.
fn kind_word(n: &NodeRec) -> &str {
    match n.label {
        NodeLabel::Symbol if n.kind == kind::MODULE => "file",
        NodeLabel::Symbol => &n.kind,
        NodeLabel::File => "file",
        NodeLabel::Service => "service",
        NodeLabel::Repository => "repository",
        NodeLabel::ApiEndpoint => "endpoint",
        NodeLabel::DbTable => "table",
        NodeLabel::Queue => "queue",
    }
}

fn candidate(n: &NodeRec) -> Candidate {
    Candidate {
        id: n.id.clone(),
        name: if n.label == NodeLabel::Symbol {
            n.qualified_name.clone()
        } else {
            display_name(n)
        },
        kind: kind_word(n).to_string(),
        path: n.file_path.clone(),
        line: n.start_line,
    }
}

/// `7`, `1,234`: every number of an answer is written like this.
fn number(n: usize) -> String {
    let mut digits = n.to_string();
    let mut at = digits.len();
    while at > 3 {
        at -= 3;
        digits.insert(at, ',');
    }
    digits
}

/// `1 caller`, `3 callers`.
fn count_of(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", number(n), if n == 1 { one } else { many })
}

/// `a class`, `an endpoint`.
fn a_word(word: &str) -> String {
    let an = word.starts_with(['a', 'e', 'i', 'o', 'u']);
    format!("{} {word}", if an { "an" } else { "a" })
}

/// `a class and 2 functions`.
fn kinds_of(nodes: &[NodeRec]) -> String {
    let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
    for n in nodes {
        *kinds.entry(kind_word(n)).or_default() += 1;
    }
    let kinds: Vec<String> = kinds
        .into_iter()
        .map(|(k, n)| match n {
            1 => a_word(k),
            n => format!("{} {}", number(n), things::many(k)),
        })
        .collect();
    in_words(&kinds)
}

/// `a`, `a and b`, `a, b, c and 4 more`, each name once.
fn named(names: impl IntoIterator<Item = String>, most: usize) -> String {
    let mut seen = BTreeSet::new();
    let names: Vec<String> = names
        .into_iter()
        .filter(|n| seen.insert(n.clone()))
        .map(|n| format!("`{n}`"))
        .collect();
    first_of(&names, most)
}

/// The first of `parts` in words, and how many more there are.
fn first_of(parts: &[String], most: usize) -> String {
    let mut shown: Vec<String> = parts.iter().take(most).cloned().collect();
    if parts.len() > most {
        shown.push(format!("{} more", number(parts.len() - most)));
    }
    in_words(&shown)
}

impl Asking<'_> {
    fn note(&mut self, text: impl Into<String>) {
        let text = text.into();
        if !self.notes.contains(&text) {
            self.notes.push(text);
        }
    }

    fn nodes(&self, ids: impl IntoIterator<Item = String>) -> Result<HashMap<String, NodeRec>> {
        let ids: BTreeSet<String> = ids.into_iter().collect();
        let ids: Vec<String> = ids.into_iter().collect();
        Ok(self.store.nodes(&ids)?.into_iter().map(|n| (n.id.clone(), n)).collect())
    }

    /// Everything `name` fits that is of the kind it was said to be.
    fn meanings_of(&self, name: &Name) -> Result<Vec<NodeRec>> {
        let mut found = meanings(self.store, &name.text)?;
        if let Some(hint) = &name.hint {
            found.retain(|n| match hint {
                Hint::Label(l) => n.label == *l,
                Hint::Kinds(kinds) => n.label == NodeLabel::Symbol && kinds.contains(&n.kind.as_str()),
                Hint::Symbol => n.label == NodeLabel::Symbol,
            });
        }
        Ok(found)
    }

    /// The thing with the id that was sent as the target for `name`, or why it
    /// cannot be the one: it is gone, the form does not ask about its kind, or
    /// the name is another thing's. (A name that fits nothing is the old name
    /// of a thing, or none at all: the id then says what is meant.)
    fn chosen(&self, id: &str, name: &Name, labels: &[NodeLabel]) -> Result<std::result::Result<NodeRec, Answer>> {
        let found = self.nodes([id.to_string()])?.remove(id);
        let Some(n) = found.filter(|n| n.kind != kind::UNRESOLVED) else {
            return Ok(Err(refused(format!(
                "The chosen target for `{}` is not in the graph any more; ask again without it.",
                name.text
            ))));
        };
        let n = self.as_file(n)?;
        if !labels.contains(&n.label) {
            return Ok(Err(refused(format!(
                "The chosen target for `{}` is {}, and this form asks about {}.",
                name.text,
                a_word(kind_word(&n)),
                labels_in_words(labels)
            ))));
        }
        let fits = meanings(self.store, &name.text)?;
        if fits.is_empty() || fits.iter().any(|f| f.id == n.id) {
            return Ok(Ok(n));
        }
        Ok(Err(refused(format!(
            "The chosen target is {}, and `{}` is not a name of that. Ask about one of the two.",
            answers::introduced(&n),
            name.text
        ))))
    }

    /// The thing `name` stands for; `place` says which name of the question it
    /// is. `labels` are the labels the form can be asked about, the likeliest
    /// first: the first one that fits is meant, and things under a later one
    /// are only mentioned. Production code comes before tests and code before
    /// documents.
    fn meant(&mut self, name: &Name, place: usize, labels: &[NodeLabel]) -> Result<Meant> {
        if let Some(id) = self.wanted.get(place).cloned() {
            return match self.chosen(&id, name, labels)? {
                Ok(n) => self.subject(n),
                Err(no) => Ok(Meant::Instead(no)),
            };
        }
        let found = self.meanings_of(name)?;
        if found.is_empty() {
            return Ok(Meant::Instead(self.nothing_called(name, labels)?));
        }
        // What this form cannot be asked about is not offered as a choice.
        let (found, unfit): (Vec<NodeRec>, Vec<NodeRec>) = found.into_iter().partition(|n| labels.contains(&n.label));
        if found.is_empty() {
            return Ok(Meant::Instead(refused(format!(
                "`{}` is {}, and this form asks about {}.",
                name.text,
                kinds_of(&unfit),
                labels_in_words(labels)
            ))));
        }
        let rank = |n: &NodeRec| {
            let document = n.label == NodeLabel::Symbol && n.kind == kind::SECTION;
            let label = labels.iter().position(|l| *l == n.label).unwrap_or(labels.len());
            (document, n.is_test, label)
        };
        let best = found.iter().map(&rank).min().unwrap_or_default();
        let (chosen, others): (Vec<NodeRec>, Vec<NodeRec>) = found.iter().cloned().partition(|n| rank(n) == best);
        if let [one] = chosen.as_slice() {
            let mut one = one.clone();
            let mut others = others;
            // A service and the package of its name: the service, unless it has
            // no link and so nothing to say.
            if one.label == NodeLabel::Service && name.hint.is_none() && !self.is_linked(&one)? {
                if let Some(i) = others.iter().position(|n| n.label == NodeLabel::File) {
                    std::mem::swap(&mut one, &mut others[i]);
                }
            }
            if !unfit.is_empty() {
                self.note(format!(
                    "The name also fits {}, which this question cannot be asked about.",
                    kinds_of(&unfit)
                ));
            }
            self.others.extend(others);
            return self.subject(one);
        }
        if let Some(subject) = self.table_of_each_database(&chosen) {
            self.others.extend(others);
            return Ok(Meant::One(subject));
        }
        let shown: Vec<Candidate> = chosen.iter().chain(&others).take(50).map(candidate).collect();
        let total = chosen.len() + others.len();
        let mut notes = Vec::new();
        if total > shown.len() {
            notes.push(format!(
                "{} this name.",
                count_of(total - shown.len(), "more thing has", "more things have")
            ));
        }
        Ok(Meant::Instead(Answer::Given(Box::new(Found {
            answered: true,
            form: Form::Card,
            understood: format!("What `{}` stands for", name.text),
            headline: format!(
                "`{}` names {}. Choose the one you mean.",
                name.text,
                count_of(total, "thing", "things")
            ),
            groups: Vec::new(),
            notes,
            candidates: shown,
            index: self.index()?,
        }))))
    }

    /// Tables of one name, each in another database: one for every product
    /// (`db/mysql`, `db/postgres`) or for every service. Which of them a line of
    /// code works with is often not written, so they are asked about together.
    fn table_of_each_database(&mut self, chosen: &[NodeRec]) -> Option<Subject> {
        let first = chosen.first()?;
        let name = compared(&first.name);
        if !chosen
            .iter()
            .all(|n| n.label == NodeLabel::DbTable && compared(&n.name) == name)
        {
            return None;
        }
        let mut parts = chosen.to_vec();
        parts.sort_by(|a, b| (&a.kind, &a.id).cmp(&(&b.kind, &b.id)));
        let of_each = parts.iter().map(|n| {
            let database = n.kind.split_once(':').map_or("no file", |(_, name)| name);
            format!("{} ({database})", n.id)
        });
        self.note(format!(
            "{} have a table `{}`, and this is about all of them. For one, ask again with its id as the target: {}.",
            count_of(parts.len(), "database", "databases"),
            first.name,
            named(of_each, TABLES_TOLD_APART)
        ));
        Some(Subject {
            node: parts[0].clone(),
            parts,
        })
    }

    /// True when an edge other than CONTAINS starts or ends at the node.
    fn is_linked(&self, n: &NodeRec) -> Result<bool> {
        let ids = [n.id.clone()];
        Ok(!self.store.edges(&ids, &[], Direction::Out)?.is_empty()
            || !self.store.edges(&ids, &[], Direction::In)?.is_empty())
    }

    /// A module is asked about as its file: its imports hang there.
    fn as_file(&self, node: NodeRec) -> Result<NodeRec> {
        if node.kind != kind::MODULE || node.label != NodeLabel::Symbol {
            return Ok(node);
        }
        let id = argus_core::file_id(&node.file_path);
        Ok(self.nodes([id.clone()])?.remove(&id).unwrap_or(node))
    }

    fn subject(&mut self, node: NodeRec) -> Result<Meant> {
        let node = self.as_file(node)?;
        let mut parts = vec![node.clone()];
        if node.label == NodeLabel::File {
            parts.extend(self.store.symbols_of_file(&node.file_path)?);
        } else if holds_members(&node) {
            let inside = format!("{}.", node.qualified_name);
            parts.extend(
                self.store
                    .symbols_of_file(&node.file_path)?
                    .into_iter()
                    .filter(|n| n.qualified_name.starts_with(&inside)),
            );
        }
        Ok(Meant::One(Subject { node, parts }))
    }

    /// Nothing in the graph has the name: say so, with what is spelled nearly so
    /// and can be asked about in this form.
    fn nothing_called(&self, name: &Name, labels: &[NodeLabel]) -> Result<Answer> {
        if !self.gone.is_empty() {
            let mut was: Vec<String> = meanings(self.graph, &name.text)?
                .into_iter()
                .map(|n| n.file_path)
                .filter(|f| self.gone.contains(f))
                .collect();
            was.sort();
            if !was.is_empty() {
                return Ok(refused(format!(
                    "`{}` was in {}, which {} gone since the repository was indexed.",
                    name.text,
                    named(was.iter().cloned(), 3),
                    if was.iter().all(|f| *f == was[0]) { "is" } else { "are" }
                )));
            }
        }
        let text = crate::names::clean_target(&name.text).text;
        let last = text.rsplit(['.', ':', '/']).next().unwrap_or(&text);
        let mut near: Vec<String> = Vec::new();
        for hit in self
            .store
            .find_prefix(last, 5)?
            .into_iter()
            .chain(self.store.search(last, 5)?)
        {
            if !near.contains(&hit.id) {
                near.push(hit.id);
            }
        }
        near.truncate(5);
        let nodes = self.nodes(near.clone())?;
        let similar: Vec<Candidate> = near
            .iter()
            .filter_map(|id| nodes.get(id))
            .filter(|n| labels.contains(&n.label))
            .map(candidate)
            .collect();
        Ok(refused_with(
            format!(
                "Nothing in the graph is called `{}`. It holds functions, classes, methods, types, files, services, \
                 endpoints, tables and queues of this repository, but no variables, constants or library code.{}{}",
                name.text,
                if self.opts.fresh {
                    ""
                } else {
                    " Files have changed since it was indexed, so a new name can be missing."
                },
                if similar.is_empty() {
                    ""
                } else {
                    " Names that are close are listed."
                }
            ),
            similar,
        ))
    }

    fn index(&self) -> Result<IndexState> {
        let run = self.store.last_run()?;
        Ok(IndexState {
            commit: self.store.repository()?.map(|(_, c)| c).unwrap_or_default(),
            files: self.files.len(),
            at: run.map_or(0, |r| if r.finished_at > 0 { r.finished_at } else { r.started_at }),
            fresh: self.opts.fresh,
        })
    }

    /// Everything a rule derives from (or to) the starts. Each fact's proof is
    /// looked up again; one that does not hold is dropped and counted.
    fn derive(&mut self, rule: Rule, starts: &[String], given: Given, bounds: &Bounds) -> Result<Explored> {
        let mut found = explore(self.store, rule, starts, given, bounds)?;
        let verdicts = check_all(&found.facts, self.store)?;
        let before = found.facts.len();
        let mut holds = verdicts.iter().map(|v| v.is_ok());
        found.facts.retain(|_| holds.next().unwrap_or(false));
        self.refuted += before - found.facts.len();
        match found.stopped {
            Some(Stopped::Time) => self.stopped = true,
            Some(Stopped::Nodes) => {
                self.stopped = true;
                self.note(format!(
                    "More than {} places are connected; the rest was not followed.",
                    number(bounds.nodes)
                ));
            }
            Some(Stopped::Steps) => {
                self.steps = Some(self.steps.map_or(bounds.steps, |s| s.min(bounds.steps)));
            }
            None => {}
        }
        Ok(found)
    }

    fn bounds(&self, rule: Rule) -> Bounds {
        Bounds::of(rule, Some(self.until))
    }

    /// Put the answer together: the notes every form shares come last.
    fn finish(&mut self, form: Form, understood: String, headline: String, groups: Vec<Group>) -> Result<Answer> {
        if self.refuted > 0 {
            self.stopped = true;
            self.note(format!(
                "{} left out: the graph changed while this was worked out.",
                count_of(self.refuted, "result was", "results were")
            ));
        }
        let mut headline = headline;
        if self.stopped {
            self.note(STOPPED_EARLY);
            // "The graph knows no caller" is only half the truth then. A card
            // is made of several answers and says it once.
            if !headline.ends_with(STOPPED_EARLY) {
                headline.push(' ');
                headline.push_str(STOPPED_EARLY);
            }
        }
        if !self.others.is_empty() {
            let text = format!(
                "The name also fits {}; {}.",
                kinds_of(&self.others),
                if self.others.len() == 1 {
                    "it is listed as another meaning"
                } else {
                    "they are listed as other meanings"
                }
            );
            self.note(text);
        }
        if !self.opts.fresh {
            self.note(
                "Files have changed since the repository was indexed, so a line can be off, a new use missing and a \
                 listed one gone.",
            );
            if !self.gone.is_empty() {
                let mut gone: Vec<String> = self.gone.iter().cloned().collect();
                gone.sort();
                let text = format!(
                    "{} gone since then, and what was in {} is left out: {}.",
                    count_of(gone.len(), "file is", "files are"),
                    if gone.len() == 1 { "it" } else { "them" },
                    named(gone, 3)
                );
                self.note(text);
            }
            self.note_changed(&groups);
        }
        let mut notes = self.notes.clone();
        if let Some(steps) = self.steps {
            notes.push(format!("Links further than {steps} steps away were not all followed."));
        }
        if !self.changed.is_empty() {
            notes.push(format!(
                "Changed since it was indexed, so look there before you rely on it: {}.",
                named(self.changed.iter().cloned(), 6)
            ));
        }
        Ok(Answer::Given(Box::new(Found {
            answered: true,
            form,
            understood,
            headline,
            groups: groups
                .into_iter()
                .filter(|g| !g.rows.is_empty() || g.more > 0)
                .collect(),
            notes,
            candidates: self.others.iter().take(20).map(candidate).collect(),
            index: self.index()?,
        })))
    }

    /// Looks which files that the answer rests on have other bytes than when
    /// they were indexed.
    fn note_changed(&mut self, groups: &[Group]) {
        let Some(root) = &self.opts.root else { return };
        let rows = groups.iter().flat_map(|g| &g.rows);
        let paths: BTreeSet<&str> = rows
            .flat_map(|r| std::iter::once(r.path.as_str()).chain(r.chain.iter().map(|s| s.path.as_str())))
            .collect();
        for path in paths {
            let Some(then) = self.hashes.get(path) else { continue };
            if Instant::now() >= self.until {
                break;
            }
            if argus_index::hash_file(&root.join(path)).is_ok_and(|(_, now)| now != *then) {
                self.changed.insert(path.to_string());
            }
        }
    }

    /// The first rows of a group, and how many were left out.
    fn group(&self, title: &str, certainty: Certainty, rows: Vec<Row>) -> Group {
        let more = rows.len().saturating_sub(self.opts.rows);
        Group {
            title: title.to_string(),
            certainty,
            rows: rows.into_iter().take(self.opts.rows).collect(),
            more,
        }
    }

    /// `rows` split into what is certain and what may be, the first under
    /// `title`, the second under the same with a word about why.
    fn groups(&self, title: &str, rows: Vec<(Certainty, Row)>) -> Vec<Group> {
        let (certain, rest): (Vec<_>, Vec<_>) = rows.into_iter().partition(|(c, _)| *c == Certainty::Certain);
        let rows = |list: Vec<(Certainty, Row)>| list.into_iter().map(|(_, r)| r).collect();
        vec![
            self.group(title, Certainty::Certain, rows(certain)),
            self.group(&format!("{title}, matched by name only"), Certainty::Maybe, rows(rest)),
        ]
    }
}

/// The labels of a form for a sentence: "a function, a class or a file".
fn labels_in_words(labels: &[NodeLabel]) -> String {
    let mut words: Vec<&str> = labels
        .iter()
        .map(|l| match l {
            NodeLabel::Symbol => "functions and classes",
            NodeLabel::File => "files",
            NodeLabel::Service => "services",
            NodeLabel::Repository => "repositories",
            NodeLabel::ApiEndpoint => "endpoints",
            NodeLabel::DbTable => "tables",
            NodeLabel::Queue => "queues",
        })
        .collect();
    match words.pop() {
        None => String::new(),
        Some(last) if words.is_empty() => last.to_string(),
        Some(last) => format!("{} and {last}", words.join(", ")),
    }
}

/// `a calls b` for a stored edge, the way it points.
fn said(e: &EdgeRec, nodes: &HashMap<String, NodeRec>) -> String {
    let name = |id: &str| {
        nodes
            .get(id)
            .map(display_name)
            .unwrap_or_else(|| id.strip_prefix("unresolved:").unwrap_or(id).to_string())
    };
    format!("{} {} {}", name(&e.from), relation(e.edge_type).verb, name(&e.to))
}

fn step(e: &EdgeRec, nodes: &HashMap<String, NodeRec>) -> Step {
    Step {
        text: said(e, nodes),
        path: e.evidence_file.clone(),
        line: e.start_line,
        certainty: Certainty::of(e),
    }
}

/// The row for a direct link: the place is the link itself.
fn edge_row(e: &EdgeRec, about: &NodeRec, nodes: &HashMap<String, NodeRec>) -> Row {
    Row {
        text: said(e, nodes),
        name: candidate(about).name,
        path: e.evidence_file.clone(),
        line: e.start_line,
        end_line: e.end_line,
        via: relation(e.edge_type).verb.to_string(),
        chain: Vec::new(),
        id: about.id.clone(),
    }
}

/// The row for something that was reached over several links. `about` is the
/// far end, `text` says what it is to the subject.
fn chain_row(text: String, about: &NodeRec, fact: &Derived, nodes: &HashMap<String, NodeRec>) -> Row {
    Row {
        text,
        name: candidate(about).name,
        path: about.file_path.clone(),
        line: about.start_line,
        end_line: about.end_line,
        via: fact.rule.def().name.to_string(),
        chain: steps(fact, nodes),
        id: about.id.clone(),
    }
}

/// Every step of a chain, each with what it is worth there.
fn steps(fact: &Derived, nodes: &HashMap<String, NodeRec>) -> Vec<Step> {
    let premises = fact.premises.iter().enumerate();
    premises
        .map(|(i, e)| Step {
            certainty: fact.certainty_at(i),
            ..step(e, nodes)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_and_counts_read_like_english() {
        let names = |n: &[&str]| named(n.iter().map(|s| s.to_string()), 3);
        assert_eq!(names(&[]), "");
        assert_eq!(names(&["a"]), "`a`");
        assert_eq!(names(&["a", "b", "a"]), "`a` and `b`");
        assert_eq!(names(&["a", "b", "c"]), "`a`, `b` and `c`");
        assert_eq!(names(&["a", "b", "c", "d", "e"]), "`a`, `b`, `c` and 2 more");
        assert_eq!(count_of(1, "caller", "callers"), "1 caller");
        assert_eq!(count_of(1234567, "caller", "callers"), "1,234,567 callers");
        let many: Vec<String> = (0..2345).map(|i| format!("n{i}")).collect();
        assert_eq!(named(many, 1), "`n0` and 2,344 more");
    }

    /// The shape the desktop app and other clients read.
    #[test]
    fn the_json_has_the_documented_shape() {
        let found = Answer::Given(Box::new(Found {
            answered: true,
            form: Form::Callers,
            understood: "Who calls or uses `f` (function, a.py:1)".into(),
            headline: "`g` uses `f`.".into(),
            groups: vec![Group {
                title: "Callers".into(),
                certainty: Certainty::Certain,
                rows: vec![Row {
                    text: "g calls f".into(),
                    name: "b.g".into(),
                    path: "b.py".into(),
                    line: 3,
                    end_line: 3,
                    via: "calls".into(),
                    chain: vec![Step {
                        text: "g calls f".into(),
                        path: "b.py".into(),
                        line: 3,
                        certainty: Certainty::Certain,
                    }],
                    id: "0123".into(),
                }],
                more: 2,
            }],
            notes: vec![],
            candidates: vec![],
            index: IndexState {
                commit: "c0ffee".into(),
                files: 2,
                at: 1_800_000_000,
                fresh: true,
            },
        }));
        let json = serde_json::to_value(&found).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "answered": true,
                "form": "callers",
                "understood": "Who calls or uses `f` (function, a.py:1)",
                "headline": "`g` uses `f`.",
                "groups": [{
                    "title": "Callers",
                    "certainty": "certain",
                    "rows": [{
                        "text": "g calls f", "name": "b.g", "path": "b.py", "line": 3, "end_line": 3, "via": "calls",
                        "chain": [{ "text": "g calls f", "path": "b.py", "line": 3, "certainty": "certain" }],
                        "id": "0123"
                    }],
                    "more": 2
                }],
                "notes": [],
                "candidates": [],
                "index": { "commit": "c0ffee", "files": 2, "at": 1_800_000_000, "fresh": true }
            })
        );
        assert_eq!(serde_json::from_value::<Answer>(json).unwrap(), found);

        let no = refused("No.");
        let json = serde_json::to_value(&no).unwrap();
        assert_eq!(
            (
                &json["answered"],
                &json["reason"],
                json["forms"].as_array().unwrap().len()
            ),
            (&serde_json::json!(false), &serde_json::json!("No."), EXAMPLES.len())
        );
        assert_eq!(json.as_object().unwrap().len(), 3);
        assert_eq!(serde_json::from_value::<Answer>(json).unwrap(), no);
    }
}
