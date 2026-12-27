//! What the graph does not know about a name: the calls that carry it and have
//! no known target, and the lines of the source that name it without a link.
//! None of this is a fact about the thing that was asked about. It is what
//! keeps an answer from sounding complete when it is not.

use super::forms::Access;
use super::source::{
    code_of, constants_of, doc_strings, has_word, in_a_name, is_handed_out, late_table, lines_of, lines_of_tables,
    lines_with, word_at, Hit, Read,
};
use super::{candidate, count_of, holds_members, Asking, Row};
use crate::file_now::FileNow;
use crate::later::Later;
pub(super) use crate::names::family;
use crate::names::{display_name, local_name};
use crate::traverse::with_members;
use anyhow::Result;
use argus_core::{
    at_top, bound, fact, kind, lang, method, unresolved_id, CallSite, Direction, EdgeRec, EdgeType, FactSite,
    ImportSite, NodeLabel, NodeRec,
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Call sites read for the names of one question.
const MAX_SITES: usize = 20_000;
/// Symbols of one name that are looked at.
const MAX_NAMESAKES: usize = 5_000;
/// Lines of text that are looked at one by one. A word that stands on more of
/// them is a word of the language of the project, not a name to follow.
const MAX_LINES: usize = 600;

/// The edges that say one symbol uses another.
const USES: [EdgeType; 5] = [
    EdgeType::Calls,
    EdgeType::References,
    EdgeType::Inherits,
    EdgeType::Implements,
    EdgeType::TestedBy,
];

/// A call that may be one of the things asked about.
#[derive(Debug, Clone)]
pub(super) struct Loose {
    pub from: NodeRec,
    /// The called name.
    pub name: String,
    pub path: String,
    pub line: i64,
    pub why: Why,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Why {
    /// Several things have the name.
    Several,
    /// The name is too common to be matched without knowing the object.
    Common,
    /// The source did not say enough.
    Open,
    /// It was matched to something else of that name, by the name alone.
    Guessed,
}

/// Files whose names and calls are read: not HTML, Markdown or configuration.
pub(super) fn is_code(path: &str) -> bool {
    argus_index::lang_of(path).is_some_and(|lang| !argus_index::is_document(lang))
}

/// Languages for which uses other than calls are read: a function passed on, a
/// type in a signature, requests, tables, queues.
pub(super) fn reads_all_uses(path: &str) -> bool {
    argus_index::lang_of(path).is_some_and(|l| l == lang::PYTHON || lang::is_script(l))
}

/// Languages for which of those uses only the types in signatures and fields are read.
fn reads_signatures(path: &str) -> bool {
    matches!(
        argus_index::lang_of(path),
        Some(lang::CSHARP | lang::GO | lang::JAVA | lang::KOTLIN | lang::RUST)
    )
}

/// Too short or too common to match on an object of unknown type.
pub(super) fn is_common(path: &str, name: &str) -> bool {
    argus_resolve::dropped_name(argus_index::lang_of(path).unwrap_or(""), name).is_some()
}

impl Asking<'_> {
    /// Calls without a known target that carry the name of one of `to`, and so
    /// may be calls of it; calls made by one of `known` are left out. With
    /// `guesses` also the calls that were matched to something else of that
    /// name by nothing but the name.
    pub(super) fn loose_calls(&mut self, to: &[NodeRec], known: &HashSet<String>, guesses: bool) -> Result<Vec<Loose>> {
        let mut families: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
        for n in to {
            if n.label == NodeLabel::Symbol && !matches!(n.kind.as_str(), kind::MODULE | kind::SECTION | kind::DOCUMENT)
            {
                families.entry(n.name.clone()).or_default().insert(family(&n.file_path));
            }
        }
        if families.is_empty() {
            return Ok(Vec::new());
        }
        let names: Vec<String> = families.keys().cloned().collect();
        let fits = |name: &str, path: &str| families.get(name).is_some_and(|f| f.contains(family(path)));

        // What the resolver kept: several candidates, none chosen.
        let ids: Vec<String> = names.iter().map(|n| unresolved_id(n)).collect();
        let mut open: BTreeMap<(String, String), (String, i64, Why)> = BTreeMap::new(); // (caller, name)
        for e in self.store.edges(&ids, &USES, Direction::In)? {
            let name = e.to.strip_prefix("unresolved:").unwrap_or(&e.to).to_string();
            if fits(&name, &e.evidence_file) {
                open.entry((e.from, name))
                    .or_insert((e.evidence_file, e.start_line, Why::Several));
            }
        }
        // What it dropped: its call site is still there.
        let sites: Vec<CallSite> = self.store.calls_named(&names, MAX_SITES)?;
        if sites.len() == MAX_SITES {
            self.stopped = true;
        }
        let namesakes = self.store.symbols_named(&names, MAX_NAMESAKES)?;
        let by_id: HashMap<&str, &str> = namesakes.iter().map(|n| (n.id.as_str(), n.name.as_str())).collect();
        let ids: Vec<String> = namesakes.iter().map(|n| n.id.clone()).collect();
        let mut linked: HashMap<(String, &str), Vec<i64>> = HashMap::new();
        let meant: HashSet<&str> = to.iter().map(|n| n.id.as_str()).collect();
        for e in self.store.edges(&ids, &[EdgeType::Calls], Direction::In)? {
            if let Some(name) = by_id.get(e.to.as_str()) {
                let guessed = guesses && e.method == method::INFERRED && !meant.contains(e.to.as_str());
                if guessed && fits(name, &e.evidence_file) {
                    open.entry((e.from.clone(), name.to_string())).or_insert((
                        e.evidence_file.clone(),
                        e.start_line,
                        Why::Guessed,
                    ));
                }
                linked.entry((e.from, name)).or_default().push(e.start_line);
            }
        }
        // The receivers of the sites that did give a link, by caller and name.
        let mut resolved: HashMap<(&str, &str), BTreeSet<&str>> = HashMap::new();
        for s in &sites {
            if let Some(lines) = linked.get(&(s.caller_id.clone(), s.name.as_str())) {
                if lines.contains(&s.line) {
                    resolved
                        .entry((&s.caller_id, &s.name))
                        .or_default()
                        .insert(s.receiver.as_str());
                }
            }
        }
        let mut left: Vec<&CallSite> = Vec::new();
        for s in &sites {
            if !fits(&s.name, &s.file_path) || open.contains_key(&(s.caller_id.clone(), s.name.clone())) {
                continue;
            }
            match resolved.get(&(s.caller_id.as_str(), s.name.as_str())) {
                // One link stands for all calls of a name in one caller, unless
                // the name is one the resolver drops: then another object is
                // another question.
                Some(receivers) if receivers.contains(s.receiver.as_str()) || !is_common(&s.file_path, &s.name) => {}
                _ if linked.contains_key(&(s.caller_id.clone(), s.name.as_str()))
                    && !is_common(&s.file_path, &s.name) => {}
                _ => left.push(s),
            }
        }
        let outside = self.not_of_here(&left)?;
        let linked = self.linked_under_another_name(&left)?;
        for s in left {
            if outside.contains(s.id.as_str()) {
                *self.not_of_here.entry((s.file_path.clone(), s.line)).or_default() += 1;
                continue;
            }
            if linked.contains(&written(s)) {
                continue;
            }
            let why = if is_common(&s.file_path, &s.name) && !s.receiver.is_empty() {
                Why::Common
            } else {
                Why::Open
            };
            open.entry((s.caller_id.clone(), s.name.clone()))
                .or_insert((s.file_path.clone(), s.line, why));
        }
        open.retain(|(from, _), _| !known.contains(from));
        let callers = self.nodes(open.keys().map(|(from, _)| from.clone()))?;
        let mut out: Vec<Loose> = open
            .into_iter()
            .filter_map(|((from, name), (path, line, why))| {
                Some(Loose {
                    from: callers.get(&from)?.clone(),
                    name,
                    path,
                    line,
                    why,
                })
            })
            .collect();
        out.sort_by(|a, b| (&a.path, a.line, &a.name, &a.from.id).cmp(&(&b.path, b.line, &b.name, &b.from.id)));
        Ok(out)
    }

    /// The decorator that hands `x` to something which then calls it by itself:
    /// a command line, a plug-in, a framework. The graph has no caller for that,
    /// only the endpoint when there is one.
    pub(super) fn registered_by(&self, x: &NodeRec) -> Result<Option<String>> {
        let called = matches!(x.kind.as_str(), kind::FUNCTION | kind::METHOD | kind::CLASS);
        let Some(root) = self
            .opts
            .root
            .as_ref()
            .filter(|_| called && x.file_path.ends_with(".py"))
        else {
            return Ok(None);
        };
        let Some(file) = FileNow::read(self.store, root, &x.file_path)? else {
            return Ok(None);
        };
        let Some(now) = file.place_of(self.store, x)? else {
            return Ok(None);
        };
        let text = file.text();
        let from = usize::try_from(now.start_line).unwrap_or(1).saturating_sub(1);
        let lines: Vec<&str> = text.lines().skip(from).take(60).collect();
        let Some(by) = registering(&lines) else {
            return Ok(None);
        };
        let endpoint = !self
            .store
            .edges(std::slice::from_ref(&x.id), &[EdgeType::ExposesApi], Direction::Out)?
            .is_empty();
        Ok((!endpoint).then_some(by))
    }

    /// Notes what calls `x` without a call in the code. `found`: something that
    /// uses it is known, or may be. When nothing is, the sentence that comes
    /// back belongs in the headline.
    pub(super) fn note_outside_callers(&mut self, x: &NodeRec, found: bool) -> Result<String> {
        let fixture = self.store.facts_of(std::slice::from_ref(&x.id), fact::FIXTURE)?.pop();
        if let Some(fixture) = fixture {
            // The graph has the tests that ask for it.
            if fixture.detail == fact::AUTOUSE {
                let (name, reach) = (display_name(x), reach_of_fixture(x));
                self.note(format!(
                    "`{name}` runs for every test in `{reach}`, also for those that do not ask for it \
                     (`autouse=True`). They are not listed here."
                ));
                if !found {
                    return Ok(format!(" pytest runs it for every test in `{reach}` by itself."));
                }
            }
        } else if let Some(by) = self.registered_by(x)? {
            self.note(format!(
                "`{}` is registered by `{by}`. What calls it through that (a command line, a framework, a test that \
                 runs it by its name) is not in the graph.",
                display_name(x)
            ));
            if !found {
                return Ok(" Something outside the graph may call it: it is registered by a decorator.".to_string());
            }
        } else if !found && x.label == NodeLabel::Symbol {
            self.note(
                "What a framework, a command line or another program starts by itself has no caller in the code.",
            );
        }
        Ok(String::new())
    }

    /// The names that an import binds to something outside the repository, by
    /// file: after `from yaml import load`, `load` is not the one of this code.
    fn names_from_outside(&self, paths: &BTreeSet<&str>) -> Result<HashSet<(String, String)>> {
        let paths: Vec<String> = paths.iter().map(|p| p.to_string()).collect();
        let mut bound: HashMap<(String, String), bool> = HashMap::new(); // (file, local name) -> outside
        let here: HashSet<&str> = self.files.iter().flat_map(|f| segments(f)).collect();
        let files: HashSet<&str> = self.files.iter().map(String::as_str).collect();
        let modules = self.go_modules(&paths)?;
        for i in self.store.imports_of(&paths)? {
            let local = local_name_of(&i);
            if local.is_empty() {
                continue;
            }
            let outside = is_outside(&i, &here, &modules) || is_of_python(&i, &files);
            // Bound twice (a fallback in `try`): outside only when both are.
            let before = bound.entry((i.file_path, local)).or_insert(outside);
            *before = *before && outside;
        }
        Ok(bound
            .into_iter()
            .filter_map(|(name, outside)| outside.then_some(name))
            .collect())
    }

    /// The paths the modules of Go start with here, when one of `paths` is in Go.
    fn go_modules(&self, paths: &[String]) -> Result<Vec<String>> {
        if !paths.iter().any(|p| argus_index::lang_of(p) == Some(lang::GO)) {
            return Ok(Vec::new());
        }
        let files: Vec<String> = self
            .files
            .iter()
            .filter(|f| f.rsplit('/').next() == Some("go.mod"))
            .cloned()
            .collect();
        let said = self.store.imports_of(&files)?.into_iter().filter(|i| i.name != "*");
        Ok(said.map(|i| i.module).collect())
    }

    /// The call sites that can mean nothing of the repository: their name, or their object,
    /// comes from outside, is of the language, or is a function that the language hands over.
    fn not_of_here<'s>(&self, sites: &[&'s CallSite]) -> Result<HashSet<&'s str>> {
        let names = self.names_from_outside(&sites.iter().map(|s| s.file_path.as_str()).collect())?;
        let of_javascript = self.of_javascript(sites)?;
        let handed_over = self.handed_over(sites)?;
        Ok(sites
            .iter()
            .filter(|s| {
                let object = (s.file_path.clone(), first_name(s).to_string());
                let is_of_rust = object.1 == "std" && s.receiver.contains("::");
                is_of_rust
                    || names.contains(&object)
                    || of_javascript.contains(&object)
                    || s.receiver.is_empty() && handed_over.contains(&(s.caller_id.clone(), s.line))
            })
            .map(|s| s.id.as_str())
            .collect())
    }

    /// The objects of JavaScript itself among the first names of `sites`, with their files:
    /// `Promise` of `Promise.resolve()`. A file that imports or has something of the name means that.
    fn of_javascript(&self, sites: &[&CallSite]) -> Result<HashSet<(String, String)>> {
        let mut found: HashSet<(String, String)> = sites
            .iter()
            .filter(|s| argus_index::lang_of(&s.file_path).is_some_and(lang::is_script))
            .map(|s| (s.file_path.clone(), first_name(s).to_string()))
            .filter(|(_, name)| argus_resolve::is_of_javascript(name))
            .collect();
        if found.is_empty() {
            return Ok(found);
        }
        let (paths, names): (BTreeSet<String>, BTreeSet<String>) = found.iter().cloned().unzip();
        for i in self.store.imports_of(&Vec::from_iter(paths))? {
            let local = local_name_of(&i);
            found.remove(&(i.file_path, local));
        }
        for n in self.store.symbols_named(&Vec::from_iter(names), MAX_NAMESAKES)? {
            found.remove(&(n.file_path, n.name));
        }
        Ok(found)
    }

    /// The callers and lines where a call by the bare name runs `resolve` or `reject` of a
    /// Promise, or a value that the markup of a component gives.
    fn handed_over(&self, sites: &[&CallSite]) -> Result<HashSet<(String, i64)>> {
        let callers: BTreeSet<&String> = sites
            .iter()
            .filter(|s| s.receiver.is_empty())
            .map(|s| &s.caller_id)
            .collect();
        let names: HashSet<&str> = sites.iter().map(|s| s.name.as_str()).collect();
        let facts = self
            .store
            .facts_of(&callers.into_iter().cloned().collect::<Vec<_>>(), fact::BOUND)?;
        let is_given = |f: &FactSite| [bound::IN_MARKUP, bound::OF_PROMISE].contains(&f.target.as_str());
        Ok(facts
            .into_iter()
            .filter(|f| is_given(f) && names.contains(f.key.as_str()))
            .map(|f| (f.symbol_id, f.line))
            .collect())
    }

    /// The names that these files import: (file, name there) -> what it is called where it comes
    /// from, "" when the import does not say it.
    fn imported_as(&self, paths: BTreeSet<&str>) -> Result<HashMap<(String, String), String>> {
        let paths: Vec<String> = paths.into_iter().map(str::to_string).collect();
        let mut found = HashMap::new();
        for i in self.store.imports_of(&paths)? {
            let local = local_name_of(&i);
            let is_said = !matches!(i.name.as_str(), "*" | "default") && i.name != local;
            found.insert((i.file_path, local), if is_said { i.name } else { String::new() });
        }
        Ok(found)
    }

    /// The calls among `sites` that have a link, to something of another name: `Card` after
    /// `import { BaseCard as Card }`, or of a file that hands `BaseCard` on as `Card`.
    fn linked_under_another_name<'s>(&self, sites: &[&'s CallSite]) -> Result<HashSet<Written<'s>>> {
        let imported = self.imported_as(sites.iter().map(|s| s.file_path.as_str()).collect())?;
        let origin = |s: &CallSite| imported.get(&(s.file_path.clone(), first_name(s).to_string()));
        // (caller, line) -> the calls there
        let mut at: HashMap<(&str, i64), Vec<&'s CallSite>> = HashMap::new();
        for s in sites.iter().copied().filter(|s| origin(s).is_some()) {
            at.entry((&s.caller_id, s.line)).or_default().push(s);
        }
        let callers: BTreeSet<&str> = at.keys().map(|(caller, _)| *caller).collect();
        let callers: Vec<String> = callers.into_iter().map(str::to_string).collect();
        let mut edges = self.store.edges(&callers, &[EdgeType::Calls], Direction::Out)?;
        edges.retain(|e| e.method == method::STATIC && at.contains_key(&(e.from.as_str(), e.start_line)));
        let targets = self.nodes(edges.iter().map(|e| e.to.clone()))?;
        // The other calls on these lines, which explain a link by their own name.
        let names: BTreeSet<String> = targets.values().map(|n| n.name.clone()).collect();
        let calls = self
            .store
            .calls_named(&names.into_iter().collect::<Vec<_>>(), MAX_SITES)?;
        let by_name: HashSet<(&str, i64, &str)> = calls
            .iter()
            .map(|s| (s.caller_id.as_str(), s.line, s.name.as_str()))
            .collect();
        let mut found = HashSet::new();
        for e in &edges {
            let place = (e.from.as_str(), e.start_line);
            let Some(target) = targets.get(&e.to) else { continue };
            if by_name.contains(&(place.0, place.1, target.name.as_str())) {
                continue;
            }
            for s in at.get(&place).into_iter().flatten() {
                let is_it = |said: &String| said.is_empty() || !s.receiver.is_empty() || *said == target.name;
                if origin(s).is_some_and(is_it) {
                    // One link stands for all calls that are written like it.
                    found.insert(written(s));
                }
            }
        }
        Ok(found)
    }

    /// The same for the lines `hits` with a name: `<Card />` has a link to `BaseCard`, which
    /// does not stand there.
    fn links_under_another_name(&self, name: &str, hits: &[Hit]) -> Result<Vec<EdgeRec>> {
        let imported = self.imported_as(hits.iter().map(|h| h.path.as_str()).collect())?;
        let origin = |path: &str| imported.get(&(path.to_string(), name.to_string()));
        let mut lines: BTreeMap<&str, BTreeMap<i64, &str>> = BTreeMap::new();
        for h in hits.iter().filter(|h| !h.import && origin(&h.path).is_some()) {
            lines.entry(&h.path).or_default().insert(h.line, &h.text);
        }
        let mut around = Vec::new();
        for (path, lines) in &lines {
            let mut symbols = self.store.symbols_of_file(path)?;
            symbols.retain(|s| {
                lines
                    .range(s.start_line..=s.end_line.max(s.start_line))
                    .next()
                    .is_some()
            });
            around.extend(symbols.into_iter().map(|s| s.id));
        }
        let text = |e: &EdgeRec| lines.get(e.evidence_file.as_str())?.get(&e.start_line).copied();
        let mut edges = self.store.edges(&around, &USES, Direction::Out)?;
        edges.retain(|e| e.method == method::STATIC && text(e).is_some());
        let targets = self.nodes(edges.iter().map(|e| e.to.clone()))?;
        edges.retain(|e| {
            let said = origin(&e.evidence_file).map_or("", String::as_str);
            let target = targets.get(&e.to).map_or("", |n| n.name.as_str());
            let is_there = text(e).is_some_and(|line| has_word(line, target));
            target != name && !is_there && (said.is_empty() || said == target)
        });
        Ok(edges)
    }

    /// One row per loose call.
    pub(super) fn loose_rows(&self, calls: &[Loose]) -> Vec<Row> {
        calls
            .iter()
            .map(|c| Row {
                text: format!(
                    "{} calls {}",
                    display_name(&c.from),
                    match c.why {
                        Why::Several => format!("{}, which names several things", c.name),
                        Why::Common => format!("{} on an object of unknown type", c.name),
                        Why::Open => format!("{}, which was not linked", c.name),
                        Why::Guessed => format!("{}, matched to another one by name only", c.name),
                    }
                ),
                name: candidate(&c.from).name,
                path: c.path.clone(),
                line: c.line,
                end_line: c.line,
                via: "may call".to_string(),
                chain: Vec::new(),
                id: c.from.id.clone(),
            })
            .collect()
    }

    /// Lines of the source that name `x` and are explained by nothing the graph
    /// has: not inside something that is linked to a thing of that name, not its
    /// definition, not an import, not a comment. An answer that tells of the calls
    /// of this name without a known target gives those it lists in `shown`; without
    /// it they are lines like the others. `None` when the text was not read.
    pub(super) fn unlinked_lines(&mut self, x: &NodeRec, shown: Option<&[Loose]>) -> Result<Option<Unlinked>> {
        let Some(root) = self.opts.root.clone() else {
            self.note("The text of the files was not searched for uses that the graph has no link for.");
            return Ok(None);
        };
        let read = lines_with(&root, &self.code_like(x), &x.name, self.until);
        self.tell_what_was_left_out(&read);
        self.not_linked(x, read.hits, shown).map(Some)
    }

    fn tell_what_was_left_out(&mut self, read: &Read) {
        self.stopped |= !read.complete;
        if read.in_long_line {
            self.note("The name is also in a very long line of a file, which was not looked at.");
        }
    }

    /// The files with code in the language of `x`, or in one that shares its code.
    pub(super) fn code_like(&self, x: &NodeRec) -> Vec<String> {
        let own = family(&x.file_path);
        let files = self.files.iter().filter(|f| is_code(f) && family(f) == own);
        files.cloned().collect()
    }

    /// Those of `hits`, the lines with the name of `x`, that nothing the graph has explains:
    /// see [`Asking::unlinked_lines`].
    pub(super) fn not_linked(&self, x: &NodeRec, hits: Vec<Hit>, shown: Option<&[Loose]>) -> Result<Unlinked> {
        if hits.len() > MAX_LINES {
            return Ok(Unlinked {
                too_many: hits.len(),
                ..Unlinked::default()
            });
        }
        // Everything that is linked to any thing of this name, or to the
        // placeholder that stands for an unknown one.
        let namesakes = self.store.symbols_named(std::slice::from_ref(&x.name), MAX_NAMESAKES)?;
        let mut ids: Vec<String> = namesakes.iter().map(|n| n.id.clone()).collect();
        ids.extend(shown.map(|_| unresolved_id(&x.name)));
        let (mut links, mut of_others) = (Linked::default(), Linked::default());
        for e in self.store.edges(&ids, &USES, Direction::In)? {
            if e.to != x.id {
                of_others.add(e.from.clone(), e.evidence_file.clone(), e.start_line);
            }
            links.add(e.from, e.evidence_file, e.start_line);
        }
        let mut elsewhere = false;
        self.through_members(x, &mut links)?;
        let is_used = !links.users.is_empty();
        for e in self.links_under_another_name(&x.name, &hits)? {
            of_others.add(e.from.clone(), e.evidence_file.clone(), e.start_line);
            links.add(e.from, e.evidence_file, e.start_line);
        }
        for l in shown.unwrap_or_default() {
            links.add(l.from.id.clone(), l.path.clone(), l.line);
        }
        let later = Later::read(self.store)?;
        let foreign = self.names_from_outside(&hits.iter().map(|h| h.path.as_str()).collect())?;

        let routes = self.routes_to(&namesakes)?;
        let makes_route = |h: &Hit| {
            (routes.iter()).any(|r| r.evidence_file == h.path && (r.start_line..=r.end_line).contains(&h.line))
        };
        let (mut rows, mut known_as) = (Vec::new(), Vec::new());
        let mut at = 0;
        while at < hits.len() {
            let path = hits[at].path.clone();
            let end = at + hits[at..].iter().take_while(|h| h.path == path).count();
            let symbols = later.with(self.store.symbols_of_file(&path)?);
            let mut defined: HashSet<(&str, i64)> = HashSet::new();
            let mut imported: Option<&Hit> = None;
            // A known user in this file is what the name was brought in for, also under a second
            // name: `from .edges import Versions as EdgeVersions`.
            let mut used = symbols.iter().any(|s| links.users.contains(&s.id));
            let mut found: Vec<Row> = Vec::new();
            // In a question about `x`, which says of other names what they are.
            let others = match shown.is_some() && path == x.file_path {
                true => self.other_names(x, &symbols)?,
                false => Vec::new(),
            };
            let is_foreign = |name: &str| foreign.contains(&(path.clone(), name.to_string()));
            let other = is_foreign(&x.name);
            let is_script = argus_index::lang_of(&path).is_some_and(lang::is_script);
            for h in &hits[at..end] {
                let of_std = |first: &str| first == "std" || is_foreign(first);
                if is_in_a_sentence(&h.text, &x.name) {
                    continue;
                }
                let others_here = self.not_of_here.get(&(h.path.clone(), h.line)).copied().unwrap_or(0);
                if others_here > 0 && others_here >= times_in(&h.text, &x.name)
                    || is_script && names_what_a_promise_gives(&h.text, &x.name)
                    || h.import && is_name_for_another(&h.text, &x.name)
                    || other && (h.import || stands_bare(&h.text, &x.name))
                    || path.ends_with(".rs") && is_behind(&h.text, &x.name, of_std)
                {
                    elsewhere = true;
                    continue;
                }
                let around = |s: &&NodeRec| s.start_line <= h.line && h.line <= s.end_line;
                let inner = symbols
                    .iter()
                    .filter(around)
                    .min_by_key(|n| (n.kind == kind::MODULE, n.end_line - n.start_line, n.id.clone()));
                // The first line inside a thing of this name that has the name defines it.
                let defines = symbols
                    .iter()
                    .filter(around)
                    .filter(|s| s.name == x.name && s.kind != kind::MODULE)
                    .find(|s| defined.insert((s.id.as_str(), s.start_line)));
                if defines.is_some() || inner.is_some_and(|s| s.id == x.id) {
                    elsewhere |= defines.is_some_and(|s| s.id != x.id);
                    continue;
                }
                let is_told = |links: &Linked| inner.is_some_and(|s| links.users.contains(&s.id)) || links.has(h);
                let is_impl = path.ends_with(".rs") && opens_its_impl(&h.text, &x.name);
                if is_told(&links) || makes_route(h) || is_impl {
                    elsewhere |= is_told(&of_others);
                    used = true;
                    continue;
                }
                // `export { Card };` and `export default Card;` in its own file hand it out. After
                // `export { Card as Tile };` others know it as `Tile`, so that line is shown when
                // the graph does not have the name.
                let is_own = h.path == x.file_path;
                if others.iter().any(|(_, line)| *line == h.line) {
                    continue;
                }
                if is_own && !h.renamed && (h.import || is_handed_out(&h.text, &x.name)) {
                    continue;
                }
                if h.import && !is_own {
                    imported = imported.or(Some(h));
                    continue;
                }
                used = true;
                found.push(Row {
                    text: cut(&h.text, &x.name),
                    name: inner.map(|n| candidate(n).name).unwrap_or_default(),
                    path: h.path.clone(),
                    line: h.line,
                    end_line: h.line,
                    via: "names it".to_string(),
                    chain: Vec::new(),
                    id: inner.map(|n| n.id.clone()).unwrap_or_default(),
                });
            }
            rows.extend(found);
            known_as.extend(others);
            // Imported and used nowhere that was read: passed on to others. The links
            // follow `export { Card } from "./Card"`, so its line says nothing more once
            // there is one.
            let hands_on = |h: &Hit| h.text.starts_with("export ") || h.text.starts_with("pub use ");
            if let Some(h) = imported.filter(|h| !used && !(is_used && hands_on(h))) {
                rows.push(Row {
                    text: cut(&h.text, &x.name),
                    path: h.path.clone(),
                    line: h.line,
                    end_line: h.line,
                    via: "imports it".to_string(),
                    ..Row::default()
                });
            }
            at = end;
        }
        rows.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
        Ok(Unlinked {
            rows,
            elsewhere,
            known_as,
            ..Unlinked::default()
        })
    }

    /// The other names that the file of `x` gives it for the rest of the project, with their
    /// lines: `export { Card as Tile };`, `export const Tile = Card;`. `there` is what is in it.
    fn other_names(&self, x: &NodeRec, there: &[NodeRec]) -> Result<Vec<(String, i64)>> {
        let module = there.iter().find(|n| n.kind == kind::MODULE);
        let module: Vec<String> = module.map(|n| n.id.clone()).into_iter().collect();
        let mut facts = self.store.facts_of(&module, fact::AT_TOP)?;
        facts.retain(|f| {
            [at_top::HANDED_OUT, at_top::ALSO].contains(&f.detail.as_str())
                && f.target == local_name(x)
                && ![f.target.as_str(), "default"].contains(&f.key.as_str())
        });
        Ok(facts.into_iter().map(|f| (f.key, f.line)).collect())
    }

    /// Adds the links to what is inside of a class: `Tracker::new()` names the class and
    /// calls its method. A guess about a method says nothing of the other lines of its caller.
    fn through_members(&self, x: &NodeRec, links: &mut Linked) -> Result<()> {
        if !holds_members(x) {
            return Ok(());
        }
        let inside = with_members(self.store, std::slice::from_ref(x))?.split_off(1);
        let inside: Vec<String> = inside.into_iter().map(|n| n.id).collect();
        let own: HashSet<&str> = inside.iter().map(String::as_str).collect();
        for e in self.store.edges(&inside, &USES, Direction::In)? {
            if e.method == method::STATIC && !own.contains(e.from.as_str()) {
                links.users.insert(e.from);
            }
            links.lines.entry(e.evidence_file).or_default().insert(e.start_line);
        }
        Ok(())
    }

    /// The links of these things and of what is inside of them to the endpoints they
    /// handle. `path("", OrderList.as_view())` makes one, so it is a line with a link.
    fn routes_to(&self, things: &[NodeRec]) -> Result<Vec<EdgeRec>> {
        let mut ids: Vec<String> = things.iter().map(|n| n.id.clone()).collect();
        for class in things.iter().filter(|n| holds_members(n)) {
            let inside = format!("{}.", class.qualified_name);
            let near = self.store.symbols_of_file(&class.file_path)?;
            let members = near.into_iter().filter(|n| n.qualified_name.starts_with(&inside));
            ids.extend(members.map(|n| n.id));
        }
        self.store.edges(&ids, &[EdgeType::ExposesApi], Direction::Out)
    }

    /// Lines of SQL, or of text that looks like a table's name in quotes, that
    /// name the table and lie in nothing that is linked to it; and the queries
    /// whose table is only known when the program runs, which may be this one.
    pub(super) fn unlinked_table_lines(
        &mut self,
        table: &NodeRec,
        users: &HashSet<String>,
    ) -> Result<Option<Unlinked>> {
        let Some(root) = self.opts.root.clone() else {
            self.note("The text of the files was not searched for uses that the graph has no link for.");
            return Ok(None);
        };
        let files: Vec<String> = self.files.iter().filter(|f| is_code(f)).cloned().collect();
        let read = lines_of_tables(&root, &files, &table.name, self.until);
        self.tell_what_was_left_out(&read);
        let (hits, others): (Vec<Hit>, Vec<Hit>) =
            read.hits.into_iter().partition(|h| names_a_table(&h.text, &table.name));
        let late = self.late_rows(others)?;
        if hits.len() > MAX_LINES {
            return Ok(Some(Unlinked {
                too_many: hits.len(),
                late,
                ..Unlinked::default()
            }));
        }
        let mut rows = self.line_rows(hits, &table.name, "names it")?;
        rows.retain(|r| !users.contains(&r.id));
        Ok(Some(Unlinked {
            rows,
            late,
            ..Unlinked::default()
        }))
    }

    /// One row per line, about the innermost thing around it.
    fn line_rows(&self, hits: Vec<Hit>, word: &str, via: &str) -> Result<Vec<Row>> {
        let mut rows = Vec::new();
        let later = Later::read(self.store)?;
        let mut symbols: (String, Vec<NodeRec>) = Default::default();
        for h in hits {
            if symbols.0 != h.path {
                symbols = (h.path.clone(), later.with(self.store.symbols_of_file(&h.path)?));
            }
            let inner = symbols
                .1
                .iter()
                .filter(|s| s.start_line <= h.line && h.line <= s.end_line)
                .min_by_key(|n| (n.kind == kind::MODULE, n.end_line - n.start_line, n.id.clone()));
            rows.push(Row {
                text: cut(&h.text, word),
                name: inner.map(|n| candidate(n).name).unwrap_or_default(),
                path: h.path,
                line: h.line,
                end_line: h.line,
                via: via.to_string(),
                chain: Vec::new(),
                id: inner.map(|n| n.id.clone()).unwrap_or_default(),
            });
        }
        Ok(rows)
    }

    fn late_rows(&self, mut hits: Vec<Hit>) -> Result<Vec<(Access, Row)>> {
        hits.retain(|h| h.late.is_some());
        let how: Vec<Access> = hits.iter().filter_map(|h| h.late).collect();
        Ok(how
            .into_iter()
            .zip(self.line_rows(hits, "", "table not known")?)
            .collect())
    }

    /// Queries in `files` that read or write a table whose name is made when
    /// the program runs.
    pub(super) fn late_queries(&mut self, files: &[String], access: Access) -> Result<Vec<Row>> {
        let Some(root) = self.opts.root.clone() else {
            self.note("The text of the files was not searched for uses that the graph has no link for.");
            return Ok(Vec::new());
        };
        let read = lines_of_tables(&root, files, "", self.until);
        if !read.complete {
            self.stopped = true;
        }
        let late = self.late_rows(read.hits)?;
        Ok(of_access(late, access))
    }

    /// The code files of a service.
    pub(super) fn files_of_service(&self, service: &str) -> Result<Vec<String>> {
        let ids = self.files.iter().filter(|f| is_code(f)).map(|f| argus_core::file_id(f));
        let mut files: Vec<String> = self
            .nodes(ids)?
            .into_values()
            .filter(|n| n.service == service)
            .map(|n| n.file_path)
            .collect();
        files.sort();
        Ok(files)
    }

    /// Known tables that the text of `code` names, by SQL or in quotes, and that
    /// `linked` (by id) does not already explain: one row per table, with the
    /// first place. Then the queries in it whose table is only known when the
    /// program runs.
    pub(super) fn tables_named_in(
        &mut self,
        code: &[&NodeRec],
        access: Access,
        linked: impl Fn(&str) -> bool,
    ) -> Result<(Vec<Row>, Vec<Row>)> {
        let Some(root) = self.opts.root.clone() else {
            self.note("The text of the files was not searched for uses that the graph has no link for.");
            return Ok(Default::default());
        };
        let tables: Vec<NodeRec> = self
            .store
            .nodes_by_label(NodeLabel::DbTable, 100_000)?
            .into_iter()
            .filter(|t| !linked(&t.id))
            .collect();
        let mut by_file: BTreeMap<&str, Vec<&NodeRec>> = BTreeMap::new();
        for n in code {
            by_file.entry(&n.file_path).or_default().push(n);
        }
        let mut found: BTreeMap<&str, Row> = BTreeMap::new();
        let mut late: Vec<(Access, Row)> = Vec::new();
        for (path, known) in by_file {
            if std::time::Instant::now() >= self.until {
                self.stopped = true;
                break;
            }
            let Some(file) = FileNow::read(self.store, &root, path)? else {
                continue;
            };
            let text = file.text();
            let mut inside: Vec<&NodeRec> = Vec::new();
            for n in known {
                inside.extend(file.place_of(self.store, n)?);
            }
            inside.sort_by(|a, b| (a.start_line, &a.id).cmp(&(b.start_line, &b.id)));
            let comment = argus_index::comment_token(path);
            let lines = lines_of(text);
            let docs = if path.ends_with(".py") {
                doc_strings(&lines)
            } else {
                Vec::new()
            };
            let constants = constants_of(&lines);
            for (i, line) in lines.iter().enumerate() {
                let at = i as i64 + 1;
                if docs.get(i) == Some(&true) {
                    continue;
                }
                let Some(n) = inside.iter().rev().find(|n| n.start_line <= at && at <= n.end_line) else {
                    continue;
                };
                let line = code_of(line, comment);
                if let Some(how) = late_table(line, &constants) {
                    let row = Row {
                        text: format!("{}: {}", display_name(n), cut(line.trim(), "")),
                        name: candidate(n).name,
                        path: path.to_string(),
                        line: at,
                        end_line: at,
                        via: "table not known".to_string(),
                        chain: Vec::new(),
                        id: n.id.clone(),
                    };
                    late.push((how, row));
                }
                for t in &tables {
                    if !found.contains_key(t.name.as_str()) && names_a_table(line, &t.name) {
                        let row = Row {
                            text: format!("{} names {}: {}", display_name(n), t.name, cut(line.trim(), &t.name)),
                            name: t.name.clone(),
                            path: path.to_string(),
                            line: at,
                            end_line: at,
                            via: "names it".to_string(),
                            chain: Vec::new(),
                            id: t.id.clone(),
                        };
                        found.insert(&t.name, row);
                    }
                }
            }
        }
        Ok((found.into_values().collect(), of_access(late, access)))
    }

    /// What the languages of `x` leave out, when they do.
    pub(super) fn language_note(&mut self, x: &NodeRec) {
        if x.file_path.is_empty() || !is_code(&x.file_path) || reads_all_uses(&x.file_path) {
            return;
        }
        let language = argus_index::lang_of(&x.file_path).unwrap_or("this language");
        let (held, named) = match reads_signatures(&x.file_path) {
            true => (
                "calls, inheritance and the types of parameters, results and fields only",
                "named in a body",
            ),
            false => ("calls and inheritance only", "named"),
        };
        self.note(format!(
            "For {language} the graph holds {held}: a function that is passed on, or a type that is {named}, shows up \
             only among the lines that name it."
        ));
    }
}

/// The rows of the queries that do what a question is about.
fn of_access(late: Vec<(Access, Row)>, access: Access) -> Vec<Row> {
    late.into_iter()
        .filter(|(how, _)| access == Access::Any || *how == Access::Any || *how == access)
        .map(|(_, row)| row)
        .collect()
}

/// What the links to a thing explain.
#[derive(Default)]
struct Linked {
    /// All lines in what is linked to it.
    users: HashSet<String>,
    /// The lines of the links themselves, by file: one can stand outside of the first
    /// definition of its user.
    lines: HashMap<String, HashSet<i64>>,
}

impl Linked {
    fn add(&mut self, user: String, path: String, line: i64) {
        self.users.insert(user);
        self.lines.entry(path).or_default().insert(line);
    }

    fn has(&self, h: &Hit) -> bool {
        self.lines.get(&h.path).is_some_and(|lines| lines.contains(&h.line))
    }
}

/// Lines that name a thing without a link to it.
#[derive(Default)]
pub(super) struct Unlinked {
    pub rows: Vec<Row>,
    /// More lines than can be told apart: their number, and no rows.
    pub too_many: usize,
    /// Other lines have the name and mean something else that is called so, as far as is known.
    pub elsewhere: bool,
    /// The names that its own file gives it for others, with their lines.
    pub known_as: Vec<(String, i64)>,
    /// For a table: queries that get the name of theirs when the program runs.
    pub late: Vec<(Access, Row)>,
}

impl Unlinked {
    /// The queries that may do to this table what a question is about.
    pub(super) fn late_for(&self, access: Access) -> Vec<Row> {
        of_access(self.late.clone(), access)
    }

    /// What a headline says of a name that is a word of the project: how many of its lines
    /// have no link is not known.
    pub(super) fn not_told_apart(&self) -> Option<String> {
        (self.too_many > 0).then(|| {
            let lines = count_of(self.too_many, "line", "lines");
            format!(" Its name stands on {lines} of the source, too many to tell apart which of them have a link.")
        })
    }
}

/// `FROM orders`, `.table("orders")`, `"order_items",`: the name as SQL, a call
/// about tables or a list of names has it. A quoted word that is also plain
/// English (`"users"`) is taken for a table only where the line says so.
fn names_a_table(line: &str, table: &str) -> bool {
    let Some(at) = word_at(line, table) else { return false };
    let (before, after) = (line[..at].trim_end(), &line[at + table.len()..]);
    let quote = ['"', '\'', '`'];
    if before.ends_with(quote) && after.starts_with(quote) {
        let (before, after) = (
            before.trim_end_matches(quote).trim_end(),
            after.trim_start_matches(quote).trim_start(),
        );
        // `fq_table("orders")`, `client.table('orders')`, `Table("orders", ...)`
        if let Some(call) = before.strip_suffix('(') {
            let name = call.rsplit(|c: char| !in_a_name(c)).next().unwrap_or("");
            if name.to_ascii_lowercase().contains("table") {
                return true;
            }
        }
        // A key, an index and a comparison are about something else.
        let other = after.starts_with([':', ']', '=']) || before.ends_with(['[', '=']) || before.ends_with(" in");
        if table.contains('_') && !other {
            return true;
        }
    }
    // A schema in front: `public.orders`, `{schema}.orders`.
    let before = before.trim_end_matches(quote);
    let before = match before.strip_suffix('.') {
        Some(rest) => rest.trim_end_matches(|c: char| c.is_alphanumeric() || matches!(c, '_' | '"' | '}' | '{' | '.')),
        None => before,
    };
    if after.trim_start().starts_with("import") {
        return false;
    }
    let word = before
        .trim_end()
        .rsplit(|c: char| !c.is_ascii_alphabetic())
        .next()
        .unwrap_or("");
    let sql = [
        "FROM", "INTO", "UPDATE", "JOIN", "TABLE", "TRUNCATE", "ONLY", "EXISTS", "USING", "MERGE",
    ]
    .iter()
    .find(|k| k.eq_ignore_ascii_case(word));
    // In small letters most of these are English as well.
    match sql {
        Some(k) if word == *k => true,
        Some(_) => {
            let line = line.to_ascii_lowercase();
            [
                "select ", "insert ", "update ", "delete ", "join ", "create ", "alter ", "drop ",
            ]
            .iter()
            .any(|k| has_word(&line, k.trim()) && line.contains(k))
                && line.contains(['"', '\'', '`'])
        }
        // `DELETE orders WHERE ...`. In small letters that is a title.
        None => word == "DELETE" || word == "INSERT",
    }
}

/// The part of a line around a word, for a row.
fn cut(line: &str, word: &str) -> String {
    const MOST: usize = 160;
    if line.chars().count() <= MOST {
        return line.to_string();
    }
    let at = word_at(line, word).unwrap_or(0);
    let before = line[..at].chars().count();
    let from = before.saturating_sub(MOST / 3);
    let part: String = line.chars().skip(from).take(MOST).collect();
    format!("{}{part}...", if from > 0 { "..." } else { "" })
}

/// The name that a call starts with: `store` of `store.open()` and of Rust's `store::open()`.
fn first_name(s: &CallSite) -> &str {
    match s.receiver.trim_start_matches("::") {
        "" => &s.name,
        receiver => receiver.split(['.', '(', '[', ':']).next().unwrap_or(""),
    }
}

/// A call as its caller writes it: the caller, the object and the name.
type Written<'s> = (&'s str, &'s str, &'s str);

fn written(s: &CallSite) -> Written<'_> {
    (&s.caller_id, &s.receiver, &s.name)
}

/// The name an import binds in its file.
fn local_name_of(i: &ImportSite) -> String {
    if !i.alias.is_empty() {
        // Rust: `tests::fs` for a `use` in `mod tests`, `pub open` for one that hands it on.
        let last = i.alias.rsplit([':', ' ']).next();
        last.unwrap_or(&i.alias).to_string()
    } else if !i.name.is_empty() && i.name != "*" && i.name != "default" {
        i.name.clone()
    } else {
        i.module.split(['.', '/']).next().unwrap_or("").to_string()
    }
}

/// True when every `word` in the line stands alone: not behind a dot and not
/// in quotes. It then is whatever the file binds the name to.
fn stands_bare(line: &str, word: &str) -> bool {
    let mut from = 0;
    while let Some(at) = word_at(&line[from..], word).map(|at| from + at) {
        if line[..at].ends_with(['.', '"', '\'', '`']) {
            return false;
        }
        from = at + word.len();
    }
    true
}

/// How often `word` stands in the line.
fn times_in(line: &str, word: &str) -> usize {
    let (mut times, mut rest) = (0, line);
    while let Some(at) = word_at(rest, word) {
        times += 1;
        rest = &rest[at + word.len()..];
    }
    times
}

/// `it("should resolve a path", ...)`: `word` is plain English, and each time it stands in the
/// line it is a word of a sentence in quotes.
fn is_in_a_sentence(line: &str, word: &str) -> bool {
    if !word.bytes().all(|b| b.is_ascii_lowercase()) {
        return false;
    }
    let (mut from, mut is_there) = (0, false);
    while let Some(at) = word_at(&line[from..], word).map(|at| from + at) {
        let (before, after) = (&line[..at], &line[at + word.len()..]);
        // `"from shop import settle"` and `"await settle(1)"` are code.
        let last = before.split_whitespace().next_back().unwrap_or("");
        let is_code = after.starts_with('(') || ["await", "from", "import", "new", "return"].contains(&last);
        let is_behind_a_word = before.ends_with(' ')
            && last.ends_with(|c: char| c.is_alphanumeric() || matches!(c, ',' | ':' | ';' | ')'));
        let is_before_a_word = after
            .strip_prefix(' ')
            .is_some_and(|rest| rest.starts_with(char::is_alphabetic));
        if is_code || !(is_behind_a_word || is_before_a_word) || !is_in_quotes(before) {
            return false;
        }
        (from, is_there) = (at + word.len(), true);
    }
    is_there
}

/// True when the text behind `before` stands in quotes, and in no hole of them (`${...}`, `{...}`).
fn is_in_quotes(before: &str) -> bool {
    let mut open: Option<(char, usize)> = None;
    let (mut last, mut is_escaped) = (' ', false);
    for (at, c) in before.char_indices() {
        match open {
            _ if is_escaped => is_escaped = false,
            Some(_) if c == '\\' => is_escaped = true,
            Some((quote, _)) if c == quote => open = None,
            // Not the one of `don't`.
            None if matches!(c, '"' | '\'' | '`') && !(c == '\'' && last.is_alphanumeric()) => open = Some((c, at)),
            _ => {}
        }
        last = c;
    }
    open.is_some_and(|(_, at)| before[at..].matches('{').count() <= before[at..].matches('}').count())
}

/// `return new Promise((resolve) => {`: `word` is what the language hands over there.
fn names_what_a_promise_gives(line: &str, word: &str) -> bool {
    line.contains("new Promise") && stands_bare(line, word)
}

/// True when every `word` in a line of an import is the name that another thing gets there:
/// `Card` of `import { BaseCard as Card }`. What a file has as its default says no other name.
fn is_name_for_another(line: &str, word: &str) -> bool {
    let mut from = 0;
    while let Some(at) = word_at(&line[from..], word).map(|at| from + at) {
        let said = line[..at].trim_end().strip_suffix(" as").unwrap_or("").trim_end();
        let other = said.rsplit([' ', ',', '{', '(', ':']).next().unwrap_or("");
        if matches!(other, "" | "default" | "*") {
            return false;
        }
        from = at + word.len();
    }
    true
}

/// True when every `word` in the line stands behind a path of Rust that starts with a name
/// that `is_foreign`: `fs::write(path)`, `std::fs::write(path)`.
fn is_behind(line: &str, word: &str, is_foreign: impl Fn(&str) -> bool) -> bool {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut from = 0;
    while let Some(at) = word_at(&line[from..], word).map(|at| from + at) {
        let mut start = at;
        while let Some(before) = line[..start].strip_suffix("::") {
            start = before.trim_end_matches(is_word).len();
        }
        let path = line[start..at].trim_start_matches("::");
        if !path.split_once("::").is_some_and(|(first, _)| is_foreign(first)) {
            return false;
        }
        from = at + word.len();
    }
    true
}

/// `impl Cart {` and `impl Label for Cart {` of Rust: the methods of `Cart` are written there,
/// so that is no use of it, as `impl From<Cart> for Total {` is one.
fn opens_its_impl(line: &str, name: &str) -> bool {
    let line = line.strip_prefix("unsafe ").unwrap_or(line);
    let Some(rest) = line.strip_prefix("impl") else {
        return false;
    };
    let of = match rest.rsplit_once(" for ") {
        Some((_, of)) => of,
        None => behind_generics(rest),
    };
    let path = of.trim_start().split(['<', ' ', '{']).next().unwrap_or("");
    path.rsplit("::").next() == Some(name)
}

/// ` Cart<T> {` of `<T: Fn(&str) -> bool> Cart<T> {`.
fn behind_generics(rest: &str) -> &str {
    let mut open = 0;
    let mut before = ' ';
    for (at, c) in rest.char_indices() {
        match c {
            '<' => open += 1,
            '>' if before != '-' => open -= 1,
            _ => {}
        }
        if open == 0 {
            return rest[at..].trim_start_matches('>');
        }
        before = c;
    }
    ""
}

/// The folders and file names (without extension) of a path.
fn segments(path: &str) -> impl Iterator<Item = &str> {
    path.split('/').map(|p| p.split_once('.').map_or(p, |(stem, _)| stem))
}

/// True when an import is surely of something that is not in the repository: a
/// relative path never is, and a package that shares its first word with a
/// folder or a file here may be it. A package of Go is told by the `modules` of
/// the repository; without one, only the standard library is known. Of Rust only
/// that is known too, since the folder of a crate can have another name.
fn is_outside(i: &ImportSite, here: &HashSet<&str>, modules: &[String]) -> bool {
    let m = i.module.as_str();
    if m.is_empty() || m.starts_with(['.', '/', '~', '#']) {
        return false;
    }
    if argus_index::lang_of(&i.file_path) == Some(lang::GO) {
        let is_below = |start: &String| {
            m.strip_prefix(start.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        };
        return match modules {
            [] => argus_core::go::is_standard(m),
            modules => !modules.iter().any(is_below),
        };
    }
    if argus_index::lang_of(&i.file_path).is_some_and(lang::is_script) {
        // `@scope/pkg` and `@/x` may be a workspace package or an alias.
        let first = m
            .trim_start_matches('@')
            .split('/')
            .find(|p| !p.is_empty())
            .unwrap_or("");
        let scoped = m.starts_with('@');
        let name = if scoped {
            m.split('/').nth(1).unwrap_or(first)
        } else {
            first
        };
        !m.starts_with("@/") && !here.contains(name) && !here.contains(first)
    } else {
        let first = m.split(['.', ':', '/']).find(|p| !p.is_empty()).unwrap_or("");
        match argus_index::lang_of(&i.file_path) {
            Some(lang::PYTHON) => !here.contains(first),
            Some(lang::RUST) => first == "std",
            _ => false,
        }
    }
}

/// True when an import is of a module that comes with Python: a file of that name
/// here is meant only when it stands beside the importing one.
fn is_of_python(i: &ImportSite, files: &HashSet<&str>) -> bool {
    let of_python = argus_index::lang_of(&i.file_path) == Some(lang::PYTHON) && argus_resolve::is_of_python(&i.module);
    let folder = i.file_path.rfind('/').map_or("", |end| &i.file_path[..=end]);
    let beside = format!("{folder}{}", i.module.replace('.', "/"));
    of_python
        && !files.contains(format!("{beside}.py").as_str())
        && !files.contains(format!("{beside}/__init__.py").as_str())
}

/// Decorators that change how a function runs, and give it to nobody.
const PLAIN_DECORATORS: [&str; 32] = [
    "abstractmethod",
    "argument",
    "asynccontextmanager",
    "cache",
    "cached_property",
    "classmethod",
    "contextmanager",
    "dataclass",
    "deleter",
    "deprecated",
    "extend_schema",
    "final",
    "functools",
    "getter",
    "jit",
    "lru_cache",
    "njit",
    "no_grad",
    "option",
    "overload",
    "override",
    "parametrize",
    "pass_context",
    "pass_obj",
    "patch",
    "property",
    "retry",
    "runtime_checkable",
    "setter",
    "singledispatch",
    "staticmethod",
    "wraps",
];

/// The class, the file or the folder for whose tests a fixture is there.
pub(super) fn reach_of_fixture(x: &NodeRec) -> String {
    if let Some((class, _)) = display_name(x).rsplit_once('.') {
        return class.to_string();
    }
    match x.file_path.strip_suffix("conftest.py") {
        Some("") => "the whole repository".to_string(),
        Some(folder) => folder.to_string(),
        None => x.file_path.clone(),
    }
}

/// The first decorator among the lines above a definition that may hand the
/// thing to something else: `@app.command("run")`, `@on_event`, `@fixture`.
fn registering(lines: &[&str]) -> Option<String> {
    lines
        .iter()
        .take_while(|l| {
            !["def ", "async def ", "class "]
                .iter()
                .any(|d| l.trim_start().starts_with(d))
        })
        .map(|l| l.trim())
        .filter(|l| l.starts_with('@'))
        .find(|l| {
            let name = l[1..].split('(').next().unwrap_or("");
            let last = name.rsplit('.').next().unwrap_or("").trim();
            !PLAIN_DECORATORS.contains(&last) && !name.contains("pytest.mark")
        })
        .map(str::to_string)
}

/// Where an edge has no target: for rows about what a thing calls.
pub(super) fn is_open(how: &str) -> bool {
    how == method::UNRESOLVED
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_of_an_import_can_give_a_name_to_another_thing() {
        for (line, wanted) in [
            ("import { BaseCard as Card } from './BaseCard';", true),
            ("    BaseCard as Card,", true),
            ("from shop import base_card as Card", true),
            ("use shop::BaseCard as Card;", true),
            ("import { Card } from './Card';", false),
            ("import { Card as Old } from './Card';", false),
            ("import { default as Card } from './Card';", false),
            ("import * as Card from './Card';", false),
            ("import { BaseCard as Card } from './Card';", false),
        ] {
            assert_eq!(is_name_for_another(line, "Card"), wanted, "{line}");
        }
    }

    #[test]
    fn a_table_is_named_by_sql_or_by_what_is_about_tables() {
        for (line, table) in [
            ("SELECT id FROM orders WHERE", "orders"),
            ("cur.execute(\"INSERT INTO orders (a) VALUES (1)\")", "orders"),
            ("\"update public.orders set a = 1\"", "orders"),
            ("client.table('orders').select()", "orders"),
            ("f\"SELECT * FROM {schema}.orders\"", "orders"),
            ("LEFT JOIN \"orders\" o", "orders"),
            ("f\"SELECT 1 FROM {fq_table('orders')}\"", "orders"),
            ("    \"order_items\",", "order_items"),
            ("MERGE orders AS o USING incoming", "orders"),
            ("\"delete from lines using orders where\"", "orders"),
            ("\"DELETE orders WHERE id = ?\"", "orders"),
        ] {
            assert!(names_a_table(line, table), "{line}");
        }
        for (line, table) in [
            ("orders = load()", "orders"),
            ("for o in orders:", "orders"),
            ("reorders FROM orders_old", "orders"),
            ("from starlette.orders import Order", "orders"),
            ("# taken from orders", "orders"),
            ("\"orders\": 0,", "orders"),
            ("payload[\"orders\"]", "orders"),
            ("if kind == \"orders\":", "orders"),
            ("\"order_items\": len(x),", "order_items"),
            ("row['order_items']", "order_items"),
            ("title = \"delete orders\"", "orders"),
        ] {
            assert!(!names_a_table(line, table), "{line}");
        }
    }

    #[test]
    fn an_import_is_outside_only_when_that_is_sure() {
        let here: HashSet<&str> = ["shop/cart.py", "packages/ui/index.ts"]
            .into_iter()
            .flat_map(segments)
            .collect();
        let import = |file: &str, module: &str| ImportSite {
            file_path: file.into(),
            module: module.into(),
            name: "load".into(),
            ..ImportSite::default()
        };
        for (file, module, outside) in [
            ("a.py", "yaml", true),
            ("a.py", ".cart", false),
            ("a.py", "shop.cart", false),
            ("a.ts", "react", true),
            ("a.ts", "./cart", false),
            ("a.ts", "@/cart", false),
            ("a.ts", "@acme/ui", false),
            ("a.ts", "@tanstack/react-query", true),
            ("a.rs", "serde", false),
            ("a.rs", "std::fs", true),
            ("a.rs", "crate::store", false),
        ] {
            assert_eq!(is_outside(&import(file, module), &here, &[]), outside, "{module}");
        }
        // Of Go only the standard library is known, until a `go.mod` says what is here.
        let modules = ["example.com/shop".to_string()];
        for (module, without, with) in [
            ("net/http", true, true),
            ("example.org/clock", false, true),
            ("example.com/shopping", false, true),
            ("example.com/shop", false, false),
            ("example.com/shop/tax", false, false),
        ] {
            let import = import("a.go", module);
            assert_eq!(is_outside(&import, &here, &[]), without, "{module}");
            assert_eq!(is_outside(&import, &here, &modules), with, "{module}");
        }
        let files = HashSet::from(["worker/queue.py", "worker/types/__init__.py", "worker/orders.py"]);
        for (file, module, outside) in [
            ("tools/wait.py", "queue", true),
            ("worker/wait.py", "queue", false),
            ("worker/wait.py", "types", false),
            ("tools/wait.py", "os.path", true),
            ("tools/wait.py", "orders", false),
            ("tools/wait.ts", "queue", false),
        ] {
            assert_eq!(is_of_python(&import(file, module), &files), outside, "{file} {module}");
        }
    }

    #[test]
    fn a_name_behind_a_module_of_rusts_library_is_not_the_one_here() {
        let behind = |line: &str| is_behind(line, "write", |first| first == "fs" || first == "std");
        for line in [
            "fs::write(path, text)?;",
            "std::fs::write(&path, text)",
            "::std::fs::write(a, b).and_then(|_| fs::write(c, d))",
        ] {
            assert!(behind(line), "{line}");
        }
        for line in [
            "write(path, text)?;",
            "store::write(path)",
            "fs::write(path, write(text))",
            "file.write(text)",
            "<Tee as Sink>::write(text)",
            "tools::fs::write(path)",
        ] {
            assert!(!behind(line), "{line}");
        }
    }

    #[test]
    fn the_line_that_opens_the_methods_of_a_type_is_no_use_of_it() {
        for line in [
            "impl Cart {",
            "impl Label for Cart {",
            "unsafe impl Send for Cart {}",
            "impl<T: Clone> Cart<T> {",
            "impl<F: Fn(&str) -> Option<String>> Cart<F> {",
            "impl<T> fmt::Display for shop::Cart<T> where T: for<'a> Read<'a> {",
        ] {
            assert!(opens_its_impl(line, "Cart"), "{line}");
        }
        for line in [
            "impl From<Cart> for Total {",
            "impl Cart for Total {",
            "impl Total<Cart> {",
            "impl<T: Cart> Total<T> {",
            "impl Label for Vec<Cart> {",
            "implement(Cart);",
            "let cart = Cart::new();",
            "impl",
        ] {
            assert!(!opens_its_impl(line, "Cart"), "{line}");
        }
    }

    #[test]
    fn an_import_binds_the_last_name_of_its_alias() {
        for (alias, local) in [
            ("start", "start"),
            ("pub start", "start"),
            ("tests::start", "start"),
            ("", "load"),
        ] {
            let import = ImportSite {
                name: "load".into(),
                alias: alias.into(),
                ..ImportSite::default()
            };
            assert_eq!(local_name_of(&import), local, "{alias}");
        }
    }

    #[test]
    fn a_call_starts_with_the_name_in_front() {
        for (receiver, first) in [
            ("", "write"),
            ("fs::", "fs"),
            ("std::fs", "std"),
            ("::std::fs", "std"),
            ("store.files", "store"),
            ("open(path)", "open"),
        ] {
            let site = CallSite {
                name: "write".into(),
                receiver: receiver.into(),
                ..CallSite::default()
            };
            assert_eq!(first_name(&site), first, "{receiver}");
        }
    }

    #[test]
    fn a_long_line_is_cut_around_the_name() {
        let line = format!("{} render {}", "x".repeat(300), "y".repeat(300));
        let short = cut(&line, "render");
        assert!(short.contains(" render ") && short.chars().count() <= 166, "{short}");
        assert_eq!(cut("a render b", "render"), "a render b");
    }

    #[test]
    fn a_decorator_that_registers_is_told_from_one_that_only_wraps() {
        let of = |text: &str| registering(&text.lines().collect::<Vec<_>>());
        assert_eq!(
            of("@unwrap.command(\"opencode\")\n@click.option(\n    \"--port\",\n)\ndef f():\n    @inner\n"),
            Some("@unwrap.command(\"opencode\")".to_string())
        );
        assert_eq!(of("@pytest.fixture\ndef f(): ..."), Some("@pytest.fixture".to_string()));
        assert_eq!(of("@property\n@functools.lru_cache(maxsize=1)\ndef f(self): ..."), None);
        assert_eq!(of("@pytest.mark.parametrize(\"a\", [1])\ndef test_f(a): ..."), None);
        assert_eq!(of("def f():\n    @app.route(\"/\")\n    def g(): ..."), None);
    }
}
