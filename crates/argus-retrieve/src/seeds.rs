//! Seeds: the symbols a task starts from.
//!
//! Two signals are combined. A name the task writes as code (`verify_token`,
//! `TaskService.create_task`, `charge()`, or the Button of a sentence) is an
//! exact seed; of a name that many things have, another word has to tell which. Every
//! other word is ordinary language, also when a symbol is called so (`check`, `filter`,
//! `page`), and is left to the full-text search over names, signatures, docs and split
//! identifier words, which gives the rest. Where the task names code, a table or a file,
//! it is clear what is meant, and the search adds only what the rest of the task is about
//! too. A file of code that is named gives the first seed: its best hit, or else what is
//! used most in it. A test that the search finds stands for the code it calls. Few seeds
//! are better than many: every seed is expanded and shown.

use crate::already::tables;
use crate::ask::is_of_a_test;
use crate::components::ByTag;
use crate::members::{around, described, hit, is_type};
use crate::names::{clean_target, files_called};
use crate::roles::Starts;
use crate::said::Said;
use crate::second_names::{told, SecondName, SecondNames};
use crate::table_users::TableUsers;
use crate::whole_type::places_among;
use anyhow::Result;
use argus_core::schema::{compared, last_part as last_part_of_table};
use argus_core::{kind, method, split_words, Direction, EdgeType, Hit};
use argus_store::GraphStore;
use serde::Serialize;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Debug, Clone, Serialize)]
pub struct Seed {
    pub hit: Hit,
    /// 1.0 for a name written in the task, 0.95 for what has a field or a column of
    /// that name; below that, the share of the best search score.
    pub relevance: f64,
    /// The task names this symbol, or something in it, and it is clear that it does: not
    /// for one of many things of a name of which no other word of the task tells which.
    pub exact: bool,
    /// Which of the names it is that the task writes as code. `None` for what
    /// search found, and for the Button of a sentence.
    pub name: Option<usize>,
    /// The name that is written, when more than one thing has it.
    pub alike: Option<Alike>,
    /// The type that this is one of several places of, by its id.
    pub place_of: Option<String>,
    /// Files with the same content as the one it is in. What they have starts nothing.
    pub copies: Vec<String>,
}

/// A name that a task writes and that several things have.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Alike {
    pub name: String,
    /// How many of them the task can mean: no test, when it speaks of none.
    pub things: usize,
    /// It is a field or a column of each of them.
    pub is_member: bool,
}

impl Seed {
    fn exact(hit: Hit) -> Seed {
        Seed {
            hit,
            relevance: 1.0,
            exact: true,
            name: None,
            alike: None,
            place_of: None,
            copies: Vec::new(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct SeedOptions {
    pub max_seeds: usize,
    /// Restrict search to one service.
    pub service: Option<String>,
    /// Search hits scoring below this share of the best hit are dropped.
    pub score_ratio: f64,
    /// Of a written name that more symbols have, only as many are exact seeds: those
    /// that other words of the task fit, or else what is used most.
    pub max_same_name: usize,
}

impl Default for SeedOptions {
    fn default() -> Self {
        SeedOptions {
            max_seeds: 3,
            service: None,
            score_ratio: 0.6,
            max_same_name: 4,
        }
    }
}

/// Weight of a test symbol when the task does not talk about tests.
const TEST_WEIGHT: f64 = 0.3;

/// Weight of what a change seldom starts from: a value ([`kind::CONSTANT`]),
/// and a heading or key of a file that says something about the program and is no
/// part of it, when the task does not talk about such files.
const ASIDE_WEIGHT: f64 = 0.6;

/// Such files are texts or settings, by their language, ...
const TEXTS: &[&str] = &["markdown"];
const SETTINGS: &[&str] = &["yaml", "toml", "json"];
/// ... and these are the words of a task about them; a file's name has its extension.
const ABOUT_TEXTS: &[&str] = &[
    "doc",
    "docs",
    "documentation",
    "readme",
    "changelog",
    "guide",
    "markdown",
    "md",
    "mdx",
];
const ABOUT_SETTINGS: &[&str] = &["config", "configuration", "settings", "yaml", "yml", "toml", "json"];

/// Where a task names code, a file or a table, search adds what has at least this share of
/// the best score and one more word of the task in its name or path, ...
const NEAR_THE_BEST: f64 = 0.85;
/// ... or this share and as many words that the task is about it.
const NEAR_AND_ABOUT: f64 = 0.7;

/// Search hits looked at. The best ones can all be tests, or the generated
/// clients of three languages, which weigh less.
const SEARCHED: usize = 128;

/// Names of a task that are looked up at most: a pasted page can hold hundreds.
const MAX_NAMES: usize = 32;

/// A word of a task, with what its surroundings say about it.
struct Word<'a> {
    text: &'a str,
    /// It is the first of a sentence or a line, where every word has a capital.
    first: bool,
    /// `()` follows.
    called: bool,
}

fn words(task: &str) -> Vec<Word<'_>> {
    let between = |c: char| c.is_whitespace() || matches!(c, '`' | ',' | ';' | '(' | ')' | '"' | '\'');
    let pieces: Vec<&str> = task.split_inclusive(between).collect();
    let mut out = Vec::new();
    let mut first = true;
    for (i, piece) in pieces.iter().enumerate() {
        let written = piece.strip_suffix(between).unwrap_or(piece);
        out.push(Word {
            text: written.trim_end_matches(['.', ':', '!', '?']),
            first,
            called: piece.ends_with('(') && pieces.get(i + 1) == Some(&")"),
        });
        if written.contains(char::is_alphanumeric) {
            first = written.ends_with(['.', ':', '!', '?']);
        }
        first |= piece.ends_with('\n');
    }
    out
}

/// Has a form that no word of ordinary language has: `verify_token`,
/// `a::b`, `src/cart.py`, `Cart.total`, `getOrder`.
fn is_shaped(word: &str) -> bool {
    word.contains('_')
        || word.contains("::")
        || word.contains('/')
        || word.split('.').filter(|p| !p.is_empty()).count() > 1
        || word
            .chars()
            .zip(word.chars().skip(1))
            .any(|(a, b)| a.is_lowercase() && b.is_uppercase())
}

/// `TaskService.create_task` also names `create_task`; a path names its file.
fn last_part(word: &str) -> &str {
    match word.rsplit_once('/') {
        Some((_, file)) => file,
        None => word.rsplit(['.', ':']).next().unwrap_or(word),
    }
}

/// `text` without what stands around a name.
fn bare(text: &str) -> &str {
    text.trim_matches(|c: char| !(c.is_alphanumeric() || c == '_'))
}

/// What stands between back ticks.
fn marked(task: &str) -> impl Iterator<Item = &str> {
    task.split('`').skip(1).step_by(2)
}

/// Words of the task that could be symbol names, most specific first:
/// backticked spans, then tokens shaped like identifiers or paths, then plain
/// words of four letters or more.
pub fn name_candidates(task: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut push = |s: &str| {
        let s = bare(s);
        if s.chars().count() >= 3 && !out.iter().any(|o| o == s) {
            out.push(s.to_string());
        }
    };
    marked(task).for_each(&mut push);
    let words = words(task);
    for w in words.iter().filter(|w| is_shaped(w.text)) {
        push(w.text);
        push(last_part(w.text));
    }
    for w in &words {
        if w.text.chars().count() >= 4 && w.text.chars().all(|c| c.is_alphanumeric()) {
            push(w.text);
        }
    }
    out.truncate(MAX_NAMES);
    out
}

/// How a task writes a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Form {
    /// In back ticks, or as a call.
    Marked,
    /// In a form that no ordinary word has: `verify_token`.
    Shaped,
    /// What is left of an address, an option or a path without its first sign: `/health`,
    /// `--json`, `~/.config`. It can be a name when only few things have it.
    Rest,
    /// Only a capital inside a sentence tells (`the Button is too small`), which a class or
    /// a component has.
    Capital,
}

/// The first signs of what is no name. One dot can stand before a method: `.save()`.
const NO_NAME: [char; 5] = ['/', '-', '~', '#', '$'];

/// A name that a task writes down.
#[derive(Debug, PartialEq, Eq)]
struct Written {
    name: String,
    form: Form,
}

impl Written {
    /// Whether it is written as code is.
    fn as_code(&self) -> bool {
        self.form != Form::Capital
    }
}

/// The names a task writes down, in back ticks first and then in the order of
/// the text. A plain word is none, whatever symbol is called so.
fn written_names(task: &str) -> Vec<Written> {
    let mut out: Vec<Written> = Vec::new();
    // Two letters are enough where it is surely a name (`cn`), and `e.g` is none.
    let mut push = |text: &str, form: Form, shortest: usize| {
        let name = bare(text);
        if name.chars().count() < shortest {
            return;
        }
        let form = match text.starts_with(NO_NAME) && !is_shaped(name) {
            true => Form::Rest,
            false => form,
        };
        match out.iter_mut().find(|w| w.name == name) {
            // `GET /health` calls `health()`.
            Some(same) if same.form == Form::Rest => same.form = form,
            Some(_) => {}
            None => out.push(Written {
                name: name.to_string(),
                form,
            }),
        }
    };
    for span in marked(task) {
        let target = clean_target(span);
        push(target.symbol.as_deref().unwrap_or(&target.text), Form::Marked, 2);
        // `src/cart.py::total`: the file tells which of them.
        push(&target.text, Form::Marked, 2);
    }
    let words = words(task);
    let has_capital = |i: usize| {
        words
            .get(i)
            .is_some_and(|w| !w.first && w.text.starts_with(char::is_uppercase))
    };
    for (i, w) in words.iter().enumerate() {
        // Two of them side by side are a title or a product: `Visual Studio`.
        let beside = has_capital(i + 1) || (i > 0 && has_capital(i - 1));
        if w.called {
            push(w.text, Form::Marked, 2);
        } else if is_shaped(w.text) {
            // `src/cart.py:12`, as an editor or a trace writes it, names the file.
            let target = clean_target(w.text);
            // A host with a port is no file: `redis.cache:6379`.
            let has_line = target.lines.is_some() && argus_index::lang_of(&target.text).is_some();
            push(if has_line { &target.text } else { w.text }, Form::Shaped, 3);
        } else if has_capital(i) && !beside {
            push(w.text, Form::Capital, 3);
        }
    }
    out.truncate(MAX_NAMES);
    out
}

/// The symbols a written name stands for: those called so, the component that a
/// template calls so, those whose qualified name ends with it (`Cart.total`), or
/// else those called like its last part.
fn called(store: &dyn GraphStore, by_tag: &ByTag, name: &str) -> Result<Vec<Hit>> {
    let hits = store.find(name)?;
    let last = last_part(name);
    if !hits.is_empty() {
        return Ok(hits);
    }
    if last == name {
        return Ok(by_tag.called(store, name)?.into_iter().map(hit).collect());
    }
    let hits = store.find(last)?;
    let end = format!(".{}", name.replace("::", "."));
    let has_owner = |h: &&Hit| h.qualified_name.ends_with(&end);
    let whole: Vec<Hit> = hits.iter().filter(has_owner).cloned().collect();
    // Not the end of `e.g`, and of a path only what looks like a name: `read/write` has none.
    let is_name =
        last.chars().count() >= 3 && (!name.contains('/') || is_shaped(last) || last.starts_with(char::is_uppercase));
    Ok(if whole.is_empty() && is_name { hits } else { whole })
}

/// A heading, a key or the whole of a file that is not code.
fn is_document(h: &Hit) -> bool {
    matches!(h.kind.as_str(), kind::SECTION | kind::DOCUMENT)
}

/// Whether a file says something about the program and is no part of it.
fn is_beside_code(path: &str) -> bool {
    argus_index::lang_of(path).is_some_and(|lang| TEXTS.contains(&lang) || SETTINGS.contains(&lang))
}

/// Full-text search, within a service when the store supports it.
pub(crate) fn search(store: &dyn GraphStore, text: &str, service: Option<&str>, limit: usize) -> Result<Vec<Hit>> {
    match store.search_in(text, service, limit) {
        Ok(hits) => Ok(hits),
        // A store without `search_in`: search everything and filter here.
        Err(_) => {
            let mut hits = store.search(text, if service.is_some() { limit * 4 } else { limit })?;
            if let Some(s) = service {
                hits.retain(|h| h.service == s);
            }
            hits.truncate(limit);
            Ok(hits)
        }
    }
}

/// Puts the code that a test calls for certain into the place of the test: the name of
/// a test often says in plain words what that code does. The code gets the score of the
/// best such test on top of its own.
fn led_by_tests(
    store: &dyn GraphStore,
    hits: Vec<(f64, Hit)>,
    with_tests: bool,
    weight: impl Fn(&Hit) -> f64,
) -> Result<Vec<(f64, Hit)>> {
    let tests: BTreeMap<String, f64> = hits
        .iter()
        .filter(|(_, h)| h.is_test)
        .map(|(score, h)| (h.id.clone(), *score))
        .collect();
    let ids: Vec<String> = tests.keys().cloned().collect();
    let mut calls = store.edges(&ids, &[EdgeType::Calls], Direction::Out)?;
    calls.retain(|e| e.method == method::STATIC);
    let called: BTreeSet<String> = calls.iter().map(|e| e.to.clone()).collect();
    let mut code = store.nodes(&called.into_iter().collect::<Vec<_>>())?;
    code.retain(|n| !n.is_test);
    let code: BTreeMap<String, Hit> = code.into_iter().map(|n| (n.id.clone(), hit(n))).collect();

    let mut led: BTreeMap<&str, f64> = BTreeMap::new();
    let mut leading: BTreeSet<&str> = BTreeSet::new();
    for e in calls.iter().filter(|e| code.contains_key(&e.to)) {
        let score = led.entry(&e.to).or_insert(0.0);
        *score = score.max(tests[&e.from]);
        leading.insert(&e.from);
    }
    let mut out: Vec<(f64, Hit)> = Vec::new();
    for (score, h) in hits {
        if with_tests || !leading.contains(h.id.as_str()) {
            out.push((score + led.remove(h.id.as_str()).unwrap_or(0.0), h));
        }
    }
    let rest = led
        .into_iter()
        .map(|(id, score)| (score * weight(&code[id]), code[id].clone()));
    out.extend(rest);
    Ok(out)
}

/// A task, as its seeds are chosen by it.
struct Asked<'a> {
    task: &'a str,
    starts: Starts<'a>,
    /// The tables it names, with what the work on them starts from.
    tables: Vec<OfTable>,
    /// The files it names.
    files: BTreeSet<String>,
    about_texts: bool,
    about_settings: bool,
    by_tag: ByTag,
    second_names: SecondNames,
}

/// A table that a task names.
struct OfTable {
    /// As names of tables are compared.
    name: String,
    /// The task calls it a table, so no symbol of that name is meant.
    is_said: bool,
    starts: Vec<Hit>,
}

impl<'a> Asked<'a> {
    fn new(store: &dyn GraphStore, task: &'a str, names: &[Written], opts: &SeedOptions) -> Result<Asked<'a>> {
        let words: BTreeSet<String> = split_words(task).into_iter().collect();
        let has_one = |list: &[&str]| list.iter().any(|w| words.contains(*w));
        Ok(Asked {
            task,
            starts: Starts::new(store, task)?,
            tables: tables_named(store, task)?,
            files: files_named(store, names, opts.max_same_name)?,
            about_texts: has_one(ABOUT_TEXTS),
            about_settings: has_one(ABOUT_SETTINGS),
            by_tag: ByTag::default(),
            second_names: SecondNames::default(),
        })
    }

    /// Whether a heading or a key is in a file of the kind that the task talks about.
    fn is_asked_for(&self, h: &Hit) -> bool {
        match argus_index::lang_of(&h.file_path) {
            Some(lang) if TEXTS.contains(&lang) => self.about_texts,
            Some(lang) if SETTINGS.contains(&lang) => self.about_settings,
            _ => self.about_texts || self.about_settings,
        }
    }

    /// A heading or a key that the task does not talk about.
    fn is_aside(&self, h: &Hit) -> bool {
        is_document(h) && !self.is_asked_for(h)
    }

    /// The files of code that the task names. The work starts there, and not at the things
    /// of a common name in other files.
    fn code(&self) -> impl Iterator<Item = &String> {
        self.files.iter().filter(|path| !is_beside_code(path))
    }

    /// Whether a name can mean this heading or key: only when nothing else has the name
    /// (`has_code`), or when the task talks about such files.
    fn is_meant_by(&self, form: Form, h: &Hit, has_code: bool) -> bool {
        let is_text = argus_index::lang_of(&h.file_path).is_some_and(|lang| TEXTS.contains(&lang));
        match form {
            Form::Marked => !has_code || !self.is_aside(h),
            // The OpenAI of a sentence is a product, and no part of a guide.
            Form::Shaped | Form::Rest => !has_code && !is_text || !self.is_aside(h),
            Form::Capital => false,
        }
    }

    /// What a hit of the search counts.
    fn weight(&self, h: &Hit) -> f64 {
        let is_test = h.is_test && !self.starts.about_tests;
        let aside = h.kind == kind::CONSTANT || is_document(h) && is_beside_code(&h.file_path) && !self.is_asked_for(h);
        let test = if is_test { TEST_WEIGHT } else { 1.0 };
        self.starts.weight(h) * test * if aside { ASIDE_WEIGHT } else { 1.0 }
    }

    /// What a written name stands for.
    fn meant(&self, store: &dyn GraphStore, w: &Written) -> Result<Meant> {
        let mut hits = called(store, &self.by_tag, &w.name)?;
        let mut otherwise = Vec::new();
        if hits.is_empty() {
            otherwise = self.second_names.called(store, &w.name)?;
            hits = otherwise.iter().map(|s| hit(s.node.clone())).collect();
        }
        // What has a field or a column of that name comes after what is named itself, and
        // before the headings of that name.
        let named: Vec<Hit> = hits.iter().filter(|h| !self.is_aside(h)).cloned().collect();
        let mut having = match w.as_code() {
            true => self.starts.that_have(store, &w.name, &named)?,
            false => Vec::new(),
        };
        // Beside a table that is named it is a column of that one, or will be.
        if !self.tables.is_empty() {
            having.retain(|h| self.tables.iter().flat_map(|t| &t.starts).any(|start| start.id == h.id));
        }
        let is_member = !having.is_empty();
        if is_member {
            hits = having;
        }
        hits.retain(|h| h.kind != kind::MODULE);
        let has_code = hits.iter().any(|h| !is_document(h));
        hits.retain(|h| !is_document(h) || self.is_meant_by(w.form, h, has_code));
        // `src/cart.py::total` is none of another file.
        if hits.iter().any(|h| self.files.contains(&h.file_path)) {
            hits.retain(|h| self.files.contains(&h.file_path));
        }
        self.starts.keep(w.as_code(), &mut hits);
        otherwise.retain(|s| hits.iter().any(|h| h.id == s.node.id));
        Ok(Meant {
            hits,
            is_member,
            otherwise,
        })
    }
}

/// What a written name stands for.
struct Meant {
    /// Those that the task can start from.
    hits: Vec<Hit>,
    /// They are not called so, but have a field or a column of that name.
    is_member: bool,
    /// They are not called so, but some file calls them so.
    otherwise: Vec<SecondName>,
}

/// The tables that a task names, and of each what describes it and the code that writes it,
/// or else some that reads it.
fn tables_named(store: &dyn GraphStore, task: &str) -> Result<Vec<OfTable>> {
    let schema = store.schema()?;
    let mut out: Vec<OfTable> = Vec::new();
    for named in tables::named(&schema, task) {
        let name = compared(last_part_of_table(&named.table.name));
        let mut starts: Vec<Hit> = around(store, described(named.table))?.map(hit).into_iter().collect();
        let TableUsers { writers, readers } = TableUsers::of(store, &named.id, named.table)?;
        let user = writers.into_iter().find(|w| !w.removes());
        starts.extend(user.or_else(|| readers.into_iter().next()).map(|u| hit(u.node)));
        match out.iter_mut().find(|t| t.name == name) {
            Some(table) => table.starts.extend(starts),
            None => out.push(OfTable {
                name,
                is_said: named.is_said,
                starts,
            }),
        }
    }
    Ok(out)
}

/// What the names that a task writes stand for.
struct Named {
    /// The symbols of each name where it is clear which are meant, the likeliest first.
    clear: Vec<Vec<Seed>>,
    /// Those of a [`Form::Rest`]. They tell nothing about what else the task means.
    rest: Vec<Vec<Seed>>,
    vague: Vec<Vague>,
    /// The names that something in the graph has.
    known: Vec<Known>,
}

/// A name with all things that have it.
struct Known {
    alike: Alike,
    ids: BTreeSet<String>,
    /// Those that some file calls so, when nothing has the name.
    otherwise: Vec<SecondName>,
}

/// A name that many things have, when nothing in the task tells which.
struct Vague {
    alike: Alike,
    /// The most used of them.
    seeds: Vec<Seed>,
    /// The work can start there. It does not at the types of a common field, at a key that
    /// many settings have, or at what only tests have.
    can_lead: bool,
}

fn named(store: &dyn GraphStore, asked: &Asked, names: &[Written], opts: &SeedOptions) -> Result<Named> {
    let in_scope = |h: &Hit| opts.service.as_deref().is_none_or(|s| h.service == s);
    let mut out: Vec<Vec<Seed>> = Vec::new();
    let mut rest: Vec<Vec<Seed>> = Vec::new();
    let mut vague: Vec<Vague> = Vec::new();
    let mut known: Vec<Known> = Vec::new();
    let mut tables: Vec<&OfTable> = asked.tables.iter().collect();
    for (n, w) in names.iter().enumerate() {
        // Every place is taken. A value holds none: it stands behind the rest.
        let taken = out.iter().filter(|seeds| seeds[0].hit.kind != kind::CONSTANT).count();
        if taken >= opts.max_seeds {
            break;
        }
        let Meant {
            mut hits,
            is_member,
            otherwise,
        } = asked.meant(store, w)?;
        // The places of a type that is written in several files are one thing.
        let of_type = places_among(store, &hits)?;
        let thing = |h: &Hit| of_type.get(&h.id).unwrap_or(&h.id).clone();
        let number_of = |hits: &[Hit]| hits.iter().map(thing).collect::<BTreeSet<_>>().len();
        let things = number_of(&hits);
        hits.retain(in_scope);
        let table = tables
            .iter()
            .position(|t| t.name == compared(last_part_of_table(&w.name)));
        if let Some(at) = table {
            let has_code = !is_member && hits.iter().any(|h| !is_document(h));
            let table = tables.remove(at);
            if table.is_said || !has_code {
                out.push(of_table(table, in_scope));
                continue;
            }
        }
        if hits.is_empty() {
            continue;
        }
        let is_many = number_of(&hits) > opts.max_same_name;
        let is_name = match w.form {
            Form::Marked => true,
            // `apiVersion` is a key in many settings.
            Form::Shaped => !hits.iter().all(|h| asked.is_aside(h)),
            Form::Rest | Form::Capital => false,
        };
        // Of `subprocess.run()` nothing is known but that something else is called `run`.
        let is_called_so = |h: &Hit| is_called(h, &w.name) || otherwise.iter().any(|s| s.node.id == h.id);
        if is_many && !(is_name && (is_member || hits.iter().all(is_called_so))) {
            continue;
        }
        let ids: BTreeSet<String> = hits.iter().map(|h| h.id.clone()).collect();
        let is_there = asked.files.contains(&hits[0].file_path);
        let mut said = Said::new(asked.task).without([w.name.as_str()]);
        if is_many && !is_there {
            said = said.without(asked.files.iter().map(|path| of_itself(path)));
        }
        let mut rated = rated(store, &said, hits)?;
        let is_told = rated[0].0 > 0;
        if is_many {
            rated.retain(|(words, _)| *words > 0 || !is_told);
        }
        if !of_type.is_empty() {
            // Of such a type the places that the rest of the task fits, or else the type itself.
            let fits = rated.iter().filter(|(words, _)| *words > 0);
            let told: BTreeSet<String> = fits.map(|(_, h)| thing(h)).collect();
            rated.retain(|(words, h)| match told.contains(&thing(h)) {
                true => *words > 0,
                false => !of_type.contains_key(&h.id),
            });
        }
        if is_many || !of_type.is_empty() {
            rated.truncate(opts.max_same_name);
        }
        let alike = Alike {
            name: w.name.clone(),
            things,
            is_member,
        };
        let is_clear = is_told || is_there || !is_many;
        let first = &rated[0].1;
        let can_lead = !is_member && !asked.is_aside(first) && !asked.starts.is_for_tests(first);
        let seed = |(_, hit): (usize, Hit)| Seed {
            relevance: if is_member { 0.95 } else { 1.0 },
            exact: is_clear,
            name: (w.as_code() && !is_member).then_some(n),
            alike: (things > 1).then(|| alike.clone()),
            place_of: of_type.get(&hit.id).cloned(),
            ..Seed::exact(hit)
        };
        let seeds = rated.into_iter().map(seed).collect();
        if w.form == Form::Rest {
            rest.push(seeds);
            continue;
        }
        match is_clear {
            true => out.push(seeds),
            false => vague.push(Vague {
                seeds,
                alike: alike.clone(),
                can_lead,
            }),
        }
        known.push(Known { alike, ids, otherwise });
    }
    // Tables whose names are plain words: "the orders table".
    out.extend(tables.into_iter().map(|t| of_table(t, in_scope)));
    out.retain(|seeds| !seeds.is_empty());
    Ok(Named {
        clear: out,
        rest,
        vague,
        known,
    })
}

/// The things of a written name, the likeliest first, each with how many of the other words
/// of the task (`said`) it has in its name and its path.
fn rated(store: &dyn GraphStore, said: &Said, hits: Vec<Hit>) -> Result<Vec<(usize, Hit)>> {
    let degrees = degrees(store, &hits)?;
    let mut rated: Vec<(usize, Hit)> = hits.into_iter().map(|h| (said.in_place(&h), h)).collect();
    rated.sort_by_cached_key(|(words, h)| {
        let degree = degrees.get(&h.id).copied().unwrap_or(0);
        (
            Reverse(*words),
            is_document(h),
            // "a test for `compress`" is one of the function.
            h.is_test,
            Reverse(degree),
            h.file_path.clone(),
            h.start_line,
        )
    });
    Ok(rated)
}

/// How much each of these is linked, by their ids. Who uses a method uses the class, so that
/// counts with all that belongs to it.
fn degrees(store: &dyn GraphStore, hits: &[Hit]) -> Result<BTreeMap<String, i64>> {
    // The ids of what counts for each.
    let mut parts: BTreeMap<&String, Vec<String>> = BTreeMap::new();
    let types = hits.iter().filter(|h| is_type(&h.kind));
    let files: BTreeSet<&str> = types.map(|h| h.file_path.as_str()).collect();
    let written = store.symbols_of_files(&files.into_iter().collect::<Vec<_>>())?;
    for h in hits {
        let own = parts.entry(&h.id).or_insert_with(|| vec![h.id.clone()]);
        if is_type(&h.kind) {
            let inside = format!("{}.", h.qualified_name);
            let members = written.get(&h.file_path).into_iter().flatten();
            let members = members.filter(|n| n.qualified_name.starts_with(&inside));
            own.extend(members.map(|n| n.id.clone()));
        }
    }
    let all: BTreeSet<&String> = parts.values().flatten().collect();
    let all: Vec<String> = all.into_iter().cloned().collect();
    let metrics = store.metrics(&all).unwrap_or_default().into_iter();
    let degrees: BTreeMap<String, i64> = metrics.map(|m| (m.id, m.degree)).collect();
    let of = |own: &[String]| own.iter().filter_map(|id| degrees.get(id)).sum();
    Ok(parts.iter().map(|(id, own)| (id.to_string(), of(own))).collect())
}

fn of_table(table: &OfTable, in_scope: impl Fn(&Hit) -> bool) -> Vec<Seed> {
    let starts = table.starts.iter().filter(|h| in_scope(h)).cloned();
    starts.map(Seed::exact).collect()
}

/// Whether the symbol has the name as it is written, with its owner when that stands there.
fn is_called(h: &Hit, name: &str) -> bool {
    let end = format!(".{}", name.replace("::", "."));
    h.name == name || format!(".{}", h.qualified_name).ends_with(&end)
}

/// What the path of a file that is named says about nothing but this file: it does not tell
/// which of many things in other files is meant. The name of a test says what it tests.
fn of_itself(path: &str) -> &str {
    match is_of_a_test(path) {
        true => path.rsplit_once('/').map_or("", |(folders, _)| folders),
        false => path,
    }
}

/// The files that are written with their path or its end. A name that many files have
/// (`index.ts`) says nothing.
fn files_named(store: &dyn GraphStore, names: &[Written], most: usize) -> Result<BTreeSet<String>> {
    let mut out = BTreeSet::new();
    for w in names.iter().filter(|w| argus_index::lang_of(&w.name).is_some()) {
        let files = files_called(store, &w.name)?;
        if files.len() <= most {
            out.extend(files);
        }
    }
    Ok(out)
}

/// The symbols `task` starts from, best first.
pub fn find_seeds(store: &dyn GraphStore, task: &str, opts: &SeedOptions) -> Result<Vec<Seed>> {
    Ok(starting_points(store, task, opts)?.seeds)
}

/// Where the work on a task starts.
#[derive(Debug, Clone, Default)]
pub struct StartingPoints {
    /// The best first.
    pub seeds: Vec<Seed>,
    /// Names that the task writes and that many things have, when nothing tells which: none
    /// of those things is a starting point, ...
    pub left_out: Vec<Alike>,
    /// ... and when the task names a file of code, none is in it.
    pub names_a_file: bool,
    /// The files that the task names, those too that are no code.
    pub files: BTreeSet<String>,
    /// Of each name that is only another name of starting points, a sentence that says so.
    pub second_names: Vec<String>,
}

/// One symbol of each name before a second of any, and values behind the rest.
fn in_turn(names: Vec<Vec<Seed>>) -> Vec<Seed> {
    let mut out: Vec<(usize, Seed)> = names
        .into_iter()
        .flat_map(|seeds| seeds.into_iter().enumerate())
        .collect();
    out.sort_by_key(|(nth, s)| (s.hit.kind == kind::CONSTANT, *nth, s.relevance < 1.0));
    out.into_iter().map(|(_, seed)| seed).collect()
}

/// The symbols `task` starts from, and what there is to say about the names in it.
pub fn starting_points(store: &dyn GraphStore, task: &str, opts: &SeedOptions) -> Result<StartingPoints> {
    let names = written_names(task);
    let asked = Asked::new(store, task, &names, opts)?;
    let Named {
        mut clear,
        rest,
        mut vague,
        known,
    } = named(store, &asked, &names, opts)?;
    let names_a_file = asked.code().next().is_some();
    if !clear.is_empty() {
        // "add `created_at` to the orders table" is clear.
        vague.retain(|v| v.can_lead);
    }
    let found = found(store, &asked, &names, &known, &clear, opts)?;
    // Where nothing tells which of many things is meant, the most used of them lead, and
    // half of the places are for the search, which knows as much.
    let mut common: Vec<Seed> = Vec::new();
    let mut behind: Vec<Seed> = Vec::new();
    if clear.is_empty() && (!names_a_file || found.is_empty()) {
        let leading: Vec<Vec<Seed>> = vague.iter().filter(|v| v.can_lead).map(|v| v.seeds.clone()).collect();
        let places = opts.max_seeds.div_ceil(2).max(leading.len());
        common = in_turn(leading);
        behind = common.split_off(places.min(common.len()));
    }
    clear.extend(rest);

    let mut seeds: Vec<Seed> = Vec::new();
    // Search never outranks a name the task wrote down.
    let named = common.into_iter().chain(in_turn(clear));
    let found = found.into_iter().map(|(share, hit)| Seed {
        relevance: 0.9 * share,
        exact: false,
        ..Seed::exact(hit)
    });
    // Where a file of code is named the work starts in it, and not in a text beside it.
    let (texts, named): (Vec<Seed>, Vec<Seed>) = named.partition(|s| names_a_file && is_document(&s.hit));
    let is_there = |s: &Seed| !texts.is_empty() && asked.code().any(|path| *path == s.hit.file_path);
    let mut found: Vec<Seed> = found.collect();
    let others = found.split_off(usize::from(found.first().is_some_and(is_there)));
    let in_order = named.into_iter().chain(found).chain(texts).chain(others).chain(behind);
    for seed in in_order {
        if !seeds.iter().any(|s| s.hit.id == seed.hit.id) {
            seeds.push(seed);
        }
    }
    let mut seeds = without_copies(store, seeds, opts.max_seeds)?;
    // Search can find one more thing of a name.
    for seed in seeds.iter_mut().filter(|s| s.alike.is_none()) {
        let mut names = known.iter().filter(|name| name.alike.things > 1);
        let name = names.find(|name| name.ids.contains(&seed.hit.id));
        seed.alike = name.map(|name| name.alike.clone());
    }
    let is_shown = |alike: &Alike| seeds.iter().any(|s| s.alike.as_ref() == Some(alike));
    let left_out = vague.into_iter().map(|v| v.alike).filter(|alike| !is_shown(alike));
    let left_out = left_out.collect();
    let second_names = known.into_iter().filter_map(|mut name| {
        name.otherwise
            .retain(|s| seeds.iter().any(|seed| seed.hit.id == s.node.id));
        (!name.otherwise.is_empty()).then(|| told(&name.alike.name, &name.otherwise))
    });
    Ok(StartingPoints {
        left_out,
        second_names: second_names.collect(),
        seeds,
        names_a_file,
        files: asked.files,
    })
}

/// What search adds to the names that a task writes, the best first, each with its share
/// of the best score. `known` are those that something in the graph has.
fn found(
    store: &dyn GraphStore,
    asked: &Asked,
    names: &[Written],
    known: &[Known],
    named: &[Vec<Seed>],
    opts: &SeedOptions,
) -> Result<Vec<(f64, Hit)>> {
    let mut hits: Vec<(f64, Hit)> = search(store, asked.task, opts.service.as_deref(), SEARCHED)?
        .into_iter()
        .map(|h| (h.score * asked.weight(&h), h))
        .collect();
    if hits.iter().any(|(_, h)| h.is_test) {
        hits = led_by_tests(store, hits, asked.starts.about_tests, |h| asked.weight(h))?;
        hits.retain(|(_, h)| opts.service.as_deref().is_none_or(|s| h.service == s));
    }
    hits.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.is_test.cmp(&b.1.is_test)));
    let best = |hits: &[(f64, Hit)]| hits.first().map_or(0.0, |(score, _)| *score);
    let mut top = best(&hits);

    let named = || named.iter().flatten();
    let files = &asked.files;
    let is_clear = !(files.is_empty() && asked.tables.is_empty() && named().all(|s| is_document(&s.hit)));
    if is_clear || asked.starts.means_a_test {
        let ids: Vec<String> = hits.iter().map(|(_, h)| h.id.clone()).collect();
        let texts = store.search_texts(&ids).unwrap_or_default();
        // The words of a name that is written say nothing about other symbols. Of one that
        // the graph does not know they do: `Gemini` is no symbol, and many are about it.
        let known = known.iter().map(|name| &name.alike.name);
        let mut written: Vec<&str> = known.chain(files).map(String::as_str).collect();
        if !asked.tables.is_empty() {
            written.push(tables::WORDS);
            written.extend(asked.tables.iter().map(|t| t.name.as_str()));
        }
        let said = Said::new(asked.task).without(written);
        let is_about = |h: &Hit| said.is_about(h, texts.get(&h.id).map_or("", String::as_str));
        if is_clear {
            let is_told = |path: &str| named().any(|s| s.hit.file_path == path);
            // "`run` in src/cargo.rs": the file only tells which of them is meant.
            let has_start = asked.code().any(|path| is_told(path));
            hits.retain(|(score, h)| {
                !has_start && files.contains(&h.file_path) && !is_told(&h.file_path)
                    || *score >= NEAR_THE_BEST * top && said.in_place(h) > 0
                    || *score >= NEAR_AND_ABOUT * top && is_about(h)
            });
            top = best(&hits);
            if !has_start {
                if let Some(first) = first_of_code(store, asked, &mut hits, opts)? {
                    top = if top > 0.0 { top } else { 1.0 };
                    hits.insert(0, (top, first));
                }
            }
        }
        // The test that is asked for comes before the code it calls.
        if asked.starts.means_a_test {
            if let Some(at) = hits.iter().position(|(_, h)| h.is_test && is_about(h)) {
                let (_, test) = hits.remove(at);
                hits.insert(0, (top, test));
            }
        }
    }
    // Beside code that the task names, search only adds what scores almost as well as its
    // best hit: the named symbol is where the work starts. The Button of a sentence is
    // used in many places, and the rest of the sentence says in which.
    let is_code = |s: &Seed| !names.iter().any(|w| !w.as_code() && w.name == s.hit.name);
    let ratio = match named().any(is_code) {
        true => opts.score_ratio.max(NEAR_THE_BEST),
        false => opts.score_ratio,
    };
    hits.retain(|(score, _)| top > 0.0 && *score >= top * ratio);
    Ok(hits.into_iter().map(|(score, h)| (score / top, h)).collect())
}

/// Where the work starts in the files of code that the task names: the best of `hits` that
/// is in one of them, which is taken out, or else what is used most there. No value.
fn first_of_code(
    store: &dyn GraphStore,
    asked: &Asked,
    hits: &mut Vec<(f64, Hit)>,
    opts: &SeedOptions,
) -> Result<Option<Hit>> {
    let can_be_first = |h: &Hit| !matches!(h.kind.as_str(), kind::MODULE | kind::DOCUMENT | kind::CONSTANT);
    let is_there = |h: &Hit| asked.code().any(|path| *path == h.file_path);
    if let Some(at) = hits.iter().position(|(_, h)| is_there(h) && can_be_first(h)) {
        return Ok(Some(hits.remove(at).1));
    }
    let mut there: Vec<Hit> = Vec::new();
    for path in asked.code() {
        there.extend(store.symbols_of_file(path)?.into_iter().map(hit));
    }
    there.retain(|h| can_be_first(h) && opts.service.as_deref().is_none_or(|s| h.service == s));
    if there.is_empty() {
        return Ok(None);
    }
    let there = rated(store, &Said::new(""), there)?;
    Ok(there.into_iter().next().map(|(_, hit)| hit))
}

/// The first `most` of these, but for what stands in a copy of a file that a better one is
/// in: the same symbol at the same lines.
fn without_copies(store: &dyn GraphStore, seeds: Vec<Seed>, most: usize) -> Result<Vec<Seed>> {
    let mut hashes: BTreeMap<String, String> = BTreeMap::new();
    let mut hash_of = |path: &str| -> Result<String> {
        if let Some(hash) = hashes.get(path) {
            return Ok(hash.clone());
        }
        let hash = store.file_info(path)?.map(|f| f.content_hash).unwrap_or_default();
        hashes.insert(path.to_string(), hash.clone());
        Ok(hash)
    };
    let mut out: Vec<Seed> = Vec::new();
    for seed in seeds {
        let h = &seed.hit;
        let is_like = |s: &Seed| {
            (&s.hit.name, &s.hit.kind, s.hit.start_line, s.hit.end_line) == (&h.name, &h.kind, h.start_line, h.end_line)
                && s.hit.file_path != h.file_path
        };
        let mut original = None;
        for (at, _) in out.iter().enumerate().filter(|(_, s)| is_like(s)) {
            let hash = hash_of(&h.file_path)?;
            if !hash.is_empty() && hash_of(&out[at].hit.file_path)? == hash {
                original = Some(at);
                break;
            }
        }
        match original {
            Some(at) => out[at].copies.push(seed.hit.file_path),
            None if out.len() < most => out.push(seed),
            None => break,
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_written_in_a_task_are_candidates() {
        let c = name_candidates(
            "Fix `TaskService.create_task`: verify_token must check expiry in auth_svc/tokens.py, see getOrderHandler.",
        );
        for want in [
            "TaskService.create_task",
            "create_task",
            "verify_token",
            "auth_svc/tokens.py",
            "tokens.py",
            "getOrderHandler",
            "expiry",
            "check",
        ] {
            assert!(c.iter().any(|x| x == want), "{want} missing in {c:?}");
        }
        assert_eq!(c[0], "TaskService.create_task", "backticked names come first");
        assert!(!c.iter().any(|x| x == "in" || x == "see" || x == "Fix"), "{c:?}");
        assert!(name_candidates("").is_empty());
    }

    #[test]
    fn only_what_is_written_like_a_name_is_one() {
        let names = |task: &str| -> Vec<String> {
            let sign = |w: Written| match w.form {
                Form::Marked | Form::Shaped => w.name,
                Form::Rest => format!("{}!", w.name),
                Form::Capital => format!("{}?", w.name),
            };
            written_names(task).into_iter().map(sign).collect()
        };
        let none: [&str; 0] = [];
        assert_eq!(names("add a filter for the project list and check every page"), none);
        assert_eq!(
            names("Fix nextStatus and routes.create_order in src/orders.py"),
            ["nextStatus", "routes.create_order", "src/orders.py"]
        );
        // Marks: back ticks, also around a signature, and the parentheses of a call.
        assert_eq!(names("the `filter` drops rows"), ["filter"]);
        assert_eq!(names("`fn charge(order: Order)` is slow"), ["charge"]);
        assert_eq!(names("why does charge() return twice"), ["charge"]);
        assert_eq!(names("cancel (by the customer) fails"), none);
        // A capital counts inside a sentence, and not beside another one.
        assert_eq!(names("Button and Modal overlap. Cards do not"), ["Modal?"]);
        assert_eq!(
            names("- Cards: the Button, Modal are too wide\nHeader is not"),
            ["Button?", "Modal?"]
        );
        assert_eq!(names("Open it in Visual Studio"), none);
        // Without its first sign an address or an option is hardly a name.
        assert_eq!(names("GET /health is slow, add `--json` to it"), ["json!", "health!"]);
        assert_eq!(names("GET /health calls health()"), ["health"]);
        assert_eq!(names("`/src/orders.py` and `.save()`"), ["src/orders.py", "save"]);
        // The line behind a file is no part of its name.
        assert_eq!(
            names("total (src/orders.py:12:5) and cart.ts#L3 fail, see tests/test_cart.py::test_total"),
            ["src/orders.py", "cart.ts", "tests/test_cart.py::test_total"]
        );
    }
}
