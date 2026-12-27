//! Compact text forms of traversal results, shared by the CLI and the MCP
//! server. Every form is line-oriented, stable for a given graph, bounded by a
//! token budget, and says what it left out.
//!
//! What lies in one file and was found the same way shares a line: the path is
//! written once, and a name is written without the path that its qualified form
//! repeats. Each line says on its own how sure it is (`[inferred 0.50]`;
//! unmarked means read from the source), because a reader may take one line out
//! of the answer (the Reviewer does).

use crate::budget::{count, Budget};
use crate::may_run::{verb, Fork, ThroughBases, MAY_RUN};
use crate::names::{display_name, local_name};
use crate::pack::{commit_line, provenance, symbol_line, with_fixtures};
use crate::resources::{about_all, asked_for, together};
use crate::sections::shares;
use crate::traverse::{chain_of, CallPlace, Deps, Impact, Reached, Trace};
use crate::users::is_property;
use argus_core::{kind, method, EdgeRec, EdgeType, NodeLabel, NodeRec};
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Entries on one line. A longer group goes on in a line of its own with the
/// path again, so that a small budget drops a few entries and not all of them.
const PER_LINE: usize = 8;
/// Targets named in the title of an impact.
const TITLE_NAMES: usize = 8;
/// Names of the targets that are counted one by one when calls carry them and
/// their target is not known.
const NAMES_COUNTED: usize = 4;

/// Callers through a type above that are named one by one. Of more their files are named.
const CALLERS_NAMED: usize = 5;
/// Files of such callers, and methods that a call may run, named at most.
const NAMED: usize = 8;

/// Lines are added while they fit; the closing lines always fit.
struct Out {
    text: String,
    budget: Budget,
    dropped: usize,
    /// Entries on the dropped lines.
    entries: usize,
    /// Tokens of the dropped lines: with so many more, all of them fit.
    missing: usize,
}

/// One line that several entries share.
struct Group {
    /// What its entries have in common: the hop or the edge type, the file.
    head: String,
    /// `[inferred 0.50]`, or nothing for what was read from the source.
    mark: String,
    entries: Vec<String>,
}

/// Entries with the same head and mark under one another, in the order in
/// which each group is first met.
fn grouped(entries: impl Iterator<Item = (String, String, String)>) -> Vec<Group> {
    let mut groups: Vec<Group> = Vec::new();
    let mut at: HashMap<(String, String), usize> = HashMap::new();
    for (head, mark, entry) in entries {
        let i = *at.entry((head.clone(), mark.clone())).or_insert_with(|| {
            groups.push(Group {
                head,
                mark,
                entries: Vec::new(),
            });
            groups.len() - 1
        });
        groups[i].entries.push(entry);
    }
    groups
}

/// A line of a section: what it costs, and how many entries are not told when it is dropped.
struct Line {
    text: String,
    cost: usize,
    entries: usize,
}

impl Line {
    fn new(text: String, entries: usize) -> Line {
        Line {
            cost: count(&text) + 1,
            text,
            entries,
        }
    }
}

/// A title with the number of entries, and the lines of the groups. Nothing when there are none.
fn section(title: &str, groups: Vec<Group>) -> Vec<Line> {
    let total: usize = groups.iter().map(|g| g.entries.len()).sum();
    if total == 0 {
        return Vec::new();
    }
    let mut lines = vec![Line::new(title.replacen("{n}", &total.to_string(), 1), 0)];
    for g in groups {
        for part in g.entries.chunks(PER_LINE) {
            let text = format!("{}{}: {}", g.head, g.mark, part.join(", "));
            lines.push(Line::new(text, part.len()));
        }
    }
    lines
}

/// What stands before and behind the budget with which all of an answer is seen.
const SEE_ALL: (&str, &str) = ("Ask with a budget of about ", " tokens to see all.");

/// How all of an answer of so many tokens is seen. They are named in hundreds.
pub fn see_all(tokens: usize) -> String {
    format!("{}{}{}", SEE_ALL.0, tokens.div_ceil(100) * 100, SEE_ALL.1)
}

/// The budget that a sentence of [`see_all`] names, whose front is cut off, and what stands
/// behind it. The words can stand in a line of code as well: that names none.
fn budget_of(rest: &str) -> Option<(usize, &str)> {
    let (tokens, after) = rest.split_once(SEE_ALL.1)?;
    Some((tokens.parse().ok()?, after))
}

/// The answer with another way to see what did not fit: the caller may know a largest budget, or
/// have several answers share one. `way` is told the budget that shows all: each part of the
/// answer names its own, and the largest is enough for every one of them.
pub fn see_more_by(answer: &str, way: impl Fn(usize) -> String) -> String {
    let mut parts = answer.split(SEE_ALL.0);
    let mut out = parts.next().unwrap_or("").to_string();
    let Some(most) = parts.clone().filter_map(budget_of).map(|(tokens, _)| tokens).max() else {
        return answer.to_string();
    };
    let way = way(most);
    for part in parts {
        out.extend(match budget_of(part) {
            Some((_, after)) => [&way, after],
            None => [SEE_ALL.0, part],
        });
    }
    out
}

impl Out {
    fn new(budget_tokens: usize, title: &str) -> Out {
        let mut out = Out {
            text: String::new(),
            budget: Budget::new(budget_tokens),
            dropped: 0,
            entries: 0,
            missing: 0,
        };
        // Kept back for the "not shown" notice and the commit line.
        out.budget.force(40usize.min(budget_tokens / 4));
        out.force(title);
        out
    }

    fn force(&mut self, line: &str) {
        self.budget.force(count(line) + 1);
        self.text.push_str(line);
        self.text.push('\n');
    }

    fn line(&mut self, line: &str) {
        self.lines(vec![Line::new(line.to_string(), 0)], usize::MAX);
    }

    /// Those of the lines that fit into `room`, a part of the budget. Without the first one, a
    /// title, the others would say nothing.
    fn lines(&mut self, lines: Vec<Line>, room: usize) {
        let mut room = Budget::new(room.min(self.budget.remaining()));
        let has_title = lines.first().is_some_and(|title| title.cost <= room.remaining());
        for line in lines {
            if has_title && room.take(line.cost) {
                self.budget.force(line.cost);
                self.text.push_str(&line.text);
                self.text.push('\n');
            } else {
                self.dropped += 1;
                self.entries += line.entries;
                self.missing += line.cost;
            }
        }
    }

    /// A title with the number of entries, and the groups that fit.
    fn section(&mut self, title: &str, groups: Vec<Group>) {
        self.lines(section(title, groups), usize::MAX);
    }

    fn finish(mut self, commit: &str, limit: usize) -> String {
        if self.dropped > 0 {
            self.text.push_str(&format!(
                "{} line(s) not shown{}. {}\n",
                self.dropped,
                if self.entries > self.dropped {
                    format!(" ({} entries)", self.entries)
                } else {
                    String::new()
                },
                see_all(limit.max(self.budget.used) + self.missing)
            ));
        }
        self.text.push_str(&commit_line(commit));
        self.text
    }
}

/// A node as the subject of an answer: where it is, what it is, and its
/// signature and the first line of its doc when `full`.
pub(crate) fn describe(n: &NodeRec, full: bool) -> String {
    if n.label == NodeLabel::File {
        return n.file_path.clone();
    }
    if n.label != NodeLabel::Symbol {
        return asked_for(n);
    }
    let name = local_name(n);
    if name.is_empty() {
        return symbol_line(n, full);
    }
    // The path stands in front: the name goes without it.
    let short = NodeRec {
        qualified_name: name.to_string(),
        ..n.clone()
    };
    symbol_line(&short, full)
}

/// A node as an entry of a line that already names its file: `Cart.total 10-18`.
pub(crate) fn entry(n: &NodeRec) -> String {
    if n.label == NodeLabel::File {
        return n.file_path.clone();
    }
    if n.label != NodeLabel::Symbol {
        return asked_for(n);
    }
    let name = local_name(n);
    if name.is_empty() {
        // The module symbol owns what is written outside any definition.
        return "top-level code".to_string();
    }
    if n.end_line > n.start_line {
        format!("{name} {}-{}", n.start_line, n.end_line)
    } else {
        format!("{name} {}", n.start_line)
    }
}

/// The file of a symbol; a resource belongs to no one file, and a file is one.
fn file_of(n: &NodeRec) -> &str {
    if n.label == NodeLabel::Symbol {
        &n.file_path
    } else {
        ""
    }
}

/// The names of the parts of what is asked about, by id, when it has several:
/// which of them a neighbour uses is worth its words then.
fn part_names<'a>(parts: impl Iterator<Item = &'a NodeRec>) -> HashMap<&'a str, &'a str> {
    let named = parts.filter(|n| n.label == NodeLabel::Symbol && n.kind != kind::MODULE);
    let names: HashMap<&str, &str> = named.map(|n| (n.id.as_str(), n.name.as_str())).collect();
    if names.len() > 1 {
        names
    } else {
        HashMap::new()
    }
}

/// ` (total)`: the part that is used, when it is not the thing itself.
fn part_used(parts: &HashMap<&str, &str>, id: &str, itself: Option<&str>) -> String {
    match parts.get(id).filter(|_| itself != Some(id)) {
        Some(name) => format!(" ({name})"),
        None => String::new(),
    }
}

/// ` at 12` when the line lies in `file`, ` at path:12` when it does not. An
/// import is kept without its line.
pub(crate) fn site(e: &EdgeRec, file: &str) -> String {
    if e.evidence_file.is_empty() || e.start_line == 0 {
        String::new()
    } else if e.evidence_file == file {
        format!(" at {}", e.start_line)
    } else {
        format!(" at {}:{}", e.evidence_file, e.start_line)
    }
}

/// `[inferred 0.50]` as for an edge, `[may run]` for a call that names another method.
fn mark(how: &str, confidence: f64) -> String {
    match how {
        MAY_RUN => format!(" [{MAY_RUN}]"),
        _ => provenance(how, confidence),
    }
}

/// `a, b and 3 more`
pub(crate) fn first_of(names: &[String], most: usize) -> String {
    match names.len() > most {
        true => format!("{} and {} more", names[..most].join(", "), names.len() - most),
        false => names.join(", "),
    }
}

/// `StripeProvider.refund src/stripe.ts:18`
fn placed(n: &NodeRec, file: &str, line: i64) -> String {
    format!("{} {file}:{line}", display_name(n))
}

/// `2 caller(s) of `Provider.refund` may run this one: ...`. They call the same method of a
/// type above, and `does` says what that means here.
fn through_bases(t: &ThroughBases, does: &str) -> String {
    let bases: Vec<String> = t.bases.iter().map(|m| format!("`{}`", display_name(m))).collect();
    let mut line = format!(
        "{} caller(s) of {} {does}",
        t.callers.len(),
        first_of(&bases, NAMES_COUNTED)
    );
    let tests = t.callers.iter().filter(|(_, n)| n.is_test).count();
    if tests > 0 {
        line.push_str(&format!(", {tests} of them in tests"));
    }
    let places: Vec<String> = if t.callers.len() <= CALLERS_NAMED {
        let place = |(e, n): &(EdgeRec, NodeRec)| placed(n, &e.evidence_file, e.start_line);
        t.callers.iter().map(place).collect()
    } else {
        let mut files: BTreeMap<&str, usize> = BTreeMap::new();
        for (e, _) in &t.callers {
            *files.entry(&e.evidence_file).or_default() += 1;
        }
        let mut files: Vec<(&str, usize)> = files.into_iter().collect();
        files.sort_by_key(|(_, n)| Reverse(*n));
        files.iter().map(|(file, n)| format!("{file} ({n})")).collect()
    };
    format!("{line}: {}", first_of(&places, NAMED))
}

/// Each of these functions with the place where it is written.
fn defined(code: &[NodeRec]) -> Vec<String> {
    code.iter().map(|n| placed(n, &n.file_path, n.start_line)).collect()
}

/// `a call of `Provider.refund` may run that of Paypal or Stripe; none is followed`
fn fork(f: &Fork) -> String {
    let name = |m: &NodeRec| {
        let name = display_name(m);
        name.strip_suffix(&format!(".{}", m.name))
            .map(str::to_string)
            .unwrap_or(name)
    };
    let mut of_name: HashMap<String, usize> = HashMap::new();
    for m in &f.runs {
        *of_name.entry(name(m)).or_default() += 1;
    }
    let types = f.runs.iter().map(|m| match name(m) {
        // Two types of one name are told apart by their files.
        name if of_name[&name] > 1 => format!("{name} ({})", m.file_path),
        name => name,
    });
    format!(
        "a call of `{}` may run that of {}; none is followed",
        display_name(&f.named),
        one_of(&types.collect::<Vec<_>>(), NAMED)
    )
}

/// `a, b or c`, `a, b or one of 3 more`
fn one_of(names: &[String], most: usize) -> String {
    match names {
        _ if names.len() > most => format!("{} or one of {} more", names[..most].join(", "), names.len() - most),
        [first @ .., last] if !first.is_empty() => format!("{} or {last}", first.join(", ")),
        _ => names.concat(),
    }
}

/// `hop 2 a/b.py`, or `hop 2` for what has no file.
fn under(what: &str, file: &str) -> String {
    if file.is_empty() {
        what.to_string()
    } else {
        format!("{what} {file}")
    }
}

/// Reached nodes by hop, file and certainty. With `sites`, the place of a
/// direct neighbour's call and what `used` says about it: further away the place
/// is not one of the target's.
fn by_hop<'a>(list: impl Iterator<Item = &'a Reached>, sites: bool, used: impl Fn(&Reached) -> String) -> Vec<Group> {
    grouped(list.map(|r| {
        let file = file_of(&r.node);
        let at = match sites && r.hops == 1 {
            true => format!("{}{}", site(&r.via, file), used(r)),
            false => String::new(),
        };
        (
            under(&format!("hop {}", r.hops), file),
            provenance(&r.method, r.confidence),
            format!("{}{at}", entry(&r.node)),
        )
    }))
}

/// What a call of the same method of a type above does to `things`.
fn may_run_one_of(things: &[NodeRec]) -> &'static str {
    match things {
        [one] if one.kind == kind::METHOD => "may run this one",
        [_] => "may run one of its methods",
        _ => "may run one of these",
    }
}

/// `49 more call(s) name `run` and their target is not known: src/a.rs:3, src/b.rs:7, ...`
fn open_calls(n: usize, by_name: &[(String, usize)], first: &[CallPlace]) -> String {
    let several = by_name.len() > 1;
    let shown = by_name.iter().take(NAMES_COUNTED);
    let mut names: Vec<String> = shown
        .map(|(name, n)| {
            if several {
                format!("`{name}` ({n})")
            } else {
                format!("`{name}`")
            }
        })
        .collect();
    if by_name.len() > names.len() {
        names.push(format!("{} other names", by_name.len() - names.len()));
    }
    let places: Vec<String> = first.iter().map(|p| format!("{}:{}", p.path, p.line)).collect();
    format!(
        "{n} more call(s) name {} and their target is not known: {}{}",
        names.join(", "),
        places.join(", "),
        if n > places.len() { ", ..." } else { "" }
    )
}

/// `at least 200` when more is known than was counted. Of nothing nobody says that.
fn at_least(n: usize, is_more: bool) -> String {
    match is_more && n > 0 {
        true => format!("at least {n}"),
        false => n.to_string(),
    }
}

/// Why more is affected than an impact lists, when the graph knows of more.
fn not_followed(i: &Impact) -> Option<String> {
    if i.beyond.stopped {
        return Some("The walk stopped at the node limit; more may be affected.".to_string());
    }
    let hubs: Vec<String> = i
        .beyond
        .hubs
        .iter()
        .map(|n| placed(n, &n.file_path, n.start_line))
        .collect();
    if !hubs.is_empty() {
        let it = if hubs.len() == 1 { "it" } else { "them" };
        let named = first_of(&hubs, NAMES_COUNTED);
        return Some(format!("Not followed, as very many use {it}: {named}"));
    }
    if i.beyond.last_step {
        return Some("More lies behind the last step.".to_string());
    }
    let tests = i.tests.len();
    i.truncated
        .then(|| format!("The walk stopped at {tests} tests; more may reach it."))
}

/// Who is affected by a change, nearest first, tests and resources apart.
pub fn render_impact(i: &Impact, commit: &str, budget_tokens: usize) -> String {
    // `a.py: f, g; table orders`: a path once for all targets in it.
    let mut title = String::new();
    let mut file = "";
    let mut told = ("", String::new());
    let targets = together(i.targets.clone());
    for n in targets.iter().take(TITLE_NAMES).map(|same| &same[0]) {
        let (here, name) = (file_of(n), display_name(n));
        // A constant and its type have one name.
        if !here.is_empty() && told == (here, name.clone()) {
            continue;
        }
        told = (here, name.clone());
        if !here.is_empty() && here == file && name != here {
            title.push_str(&format!(", {name}"));
            continue;
        }
        if !title.is_empty() {
            title.push_str("; ");
        }
        file = here;
        title.push_str(&match n.label {
            NodeLabel::Symbol if name != here => format!("{here}: {name}"),
            NodeLabel::Symbol => name,
            _ => asked_for(n),
        });
    }
    if targets.len() > TITLE_NAMES {
        title.push_str(&format!(" and {} more", targets.len() - TITLE_NAMES));
    }
    for line in targets.iter().take(TITLE_NAMES).filter_map(about_all) {
        title.push_str(&format!("\n{line}"));
    }
    let mut out = Out::new(budget_tokens, &format!("# Impact of changing {title}"));
    let linked: HashSet<&str> = i.tests_by_message.iter().map(|r| r.node.id.as_str()).collect();
    let is_linked = |r: &&Reached| linked.contains(r.node.id.as_str());
    let (met_by_message, tests): (Vec<&Reached>, Vec<&Reached>) = i.tests.iter().partition(is_linked);
    // Each call that nothing links to its target may be one more user.
    let is_open = i.same_name > 0 || !i.through_bases.callers.is_empty();
    out.force(&format!(
        "{} symbol(s) affected in {} file(s), {} service(s); {} test(s){}.",
        at_least(i.affected.len(), i.beyond.code || is_open),
        i.files.len(),
        i.services.len(),
        at_least(tests.len(), i.beyond.tests || is_open),
        match tests.first() {
            Some(first) if i.is_far => format!(", the nearest in {} steps", first.hops),
            None if i.beyond.tests => " found, but not all that leads there was looked at".to_string(),
            _ => String::new(),
        }
    ));
    if !i.tests_by_message.is_empty() {
        // There can be hundreds, and what they run is not known: the nearest are enough.
        let all: Vec<NodeRec> = i.tests_by_message.iter().map(|r| r.node.clone()).collect();
        let n = all.len() - i.fixtures.len();
        out.force(&format!(
            "{}{} linked through a message{}: {}",
            if i.beyond.tests_by_message { "at least " } else { "" },
            with_fixtures(n, format!("{n} test(s)"), i.fixtures.len()),
            i.guessed.as_ref().map_or(String::new(), |why| format!(", {why}")),
            first_of(&defined(&all), NAMED)
        ));
    }
    if let Some(why) = not_followed(i) {
        out.force(&why);
    }
    let guessed = tests.iter().filter(|r| r.method != method::STATIC).count();
    if i.unresolved_edges > 0 || i.inferred_paths > 0 || guessed > 0 {
        let and_tests = match guessed {
            0 => String::new(),
            n => format!(" and {n} test(s)"),
        };
        out.force(&format!(
            "Not verified: {} unresolved edge(s) near the targets, {} affected symbol(s){and_tests} reached only by a \
             guess.",
            i.unresolved_edges, i.inferred_paths
        ));
    }
    if i.same_name > 0 {
        out.force(&open_calls(i.same_name, &i.same_name_counts, &i.same_name_places));
    }
    if !i.through_bases.callers.is_empty() {
        out.force(&through_bases(&i.through_bases, may_run_one_of(&i.targets)));
    }
    if !i.same_below.is_empty() {
        out.force(&format!(
            "The same method in {} type(s) that extend or implement this one: {}",
            i.same_below.len(),
            first_of(&defined(&i.same_below), NAMED)
        ));
    }
    let parts = part_names(i.targets.iter().chain(&i.members));
    let itself = match i.targets.as_slice() {
        [one] => Some(one.id.as_str()),
        _ => None,
    };
    let code = by_hop(i.affected.iter(), true, |r| part_used(&parts, &r.parent, itself));
    let title = match parts.is_empty() {
        true => "## Affected code ({n})",
        false => "## Affected code ({n}), in brackets what it uses",
    };
    out.section(title, code);
    let nothing = |_: &Reached| String::new();
    out.section("## Tests to run ({n})", by_hop(tests.into_iter(), false, nothing));
    // The line above names the first of them and counts the fixtures apart.
    let first = i.tests_by_message.iter().take(NAMED).map(|r| &r.node.id);
    let told: HashSet<&String> = first.chain(&i.fixtures).collect();
    let more = met_by_message.into_iter().filter(|r| !told.contains(&r.node.id));
    out.section(
        "## More near tests linked through a message ({n})",
        by_hop(more, false, nothing),
    );
    let resources = i.endpoints.iter().chain(&i.tables).chain(&i.queues);
    out.section("## APIs, tables and queues ({n})", by_hop(resources, false, nothing));
    out.section(
        "## Services that depend on it ({n})",
        by_hop(i.dependent_services.iter(), false, nothing),
    );
    let importers = by_hop(i.importers.iter(), false, nothing);
    out.section("## Files that import it, without a use found in them ({n})", importers);
    let helpers = by_hop(i.test_helpers.iter(), true, nothing);
    out.section("## Test code that uses it and is no test ({n})", helpers);
    if !i.services.is_empty() {
        out.line(&format!("services: {}", i.services.join(", ")));
    }
    out.finish(commit, budget_tokens)
}

/// The execution flow from or to a symbol: what was reached by hop, file and
/// the file its call is written in, each with the line of the call.
pub fn render_trace(t: &Trace, commit: &str, budget_tokens: usize) -> String {
    let direction = if t.downstream {
        "what runs after"
    } else {
        "what leads to"
    };
    let mut out = Out::new(
        budget_tokens,
        &format!("# Flow: {direction} {}", describe(&t.root, false)),
    );
    if t.truncated {
        out.force("The walk stopped at the node limit; more is reached than is listed.");
    }
    if t.steps.is_empty() && t.forks.is_empty() && t.through_bases.is_empty() {
        out.force(match t.root.kind == kind::CONSTANT {
            true => "No steps found in the graph: a constant does not run. Ask what uses it.",
            false => "No steps found in the graph.",
        });
    }
    if let Some(line) = about_all(std::iter::once(&t.root).chain(&t.also)) {
        out.force(&line);
    }
    // What is not followed is said right behind the step that it goes on from.
    let last = t.steps.last().map_or(0, |r| r.hops);
    let hop_of = |id: &str| match t.steps.iter().find(|r| r.node.id == id) {
        Some(step) => step.hops,
        None if id == t.root.id => 0,
        None => last,
    };
    let mut open: Vec<(u8, String)> = t.forks.iter().map(|f| (hop_of(&f.named.id), fork(f))).collect();
    open.extend(t.through_bases.iter().map(|(method, callers)| {
        let does = format!("may run `{}`, not followed", display_name(method));
        (hop_of(&method.id), through_bases(callers, &does))
    }));
    for hop in 0..=last {
        let steps = grouped(t.steps.iter().filter(|r| r.hops == hop).map(|r| {
            let file = file_of(&r.node);
            let written = r.via.evidence_file.as_str();
            let mut head = under(&format!("hop {}", r.hops), file);
            // The line of an entry is one of the calling file, named once.
            if !written.is_empty() && written != file {
                head.push_str(&format!(" from {written}"));
            }
            (
                head,
                mark(&r.method, r.confidence),
                format!("{}{}", entry(&r.node), site(&r.via, written)),
            )
        }));
        for g in steps {
            for part in g.entries.chunks(PER_LINE) {
                out.line(&format!("{}{}: {}", g.head, g.mark, part.join(", ")));
            }
        }
        for (_, text) in open.iter().filter(|(at, _)| *at == hop) {
            out.line(text);
        }
    }
    if t.steps.iter().any(|r| r.method == MAY_RUN) {
        out.line(
            "[may run]: reached over a call of the same method of a base type or an interface; which one runs is not \
             in the source.",
        );
    }
    let unknown = grouped(t.unresolved.iter().map(|e| {
        (
            format!("unresolved (several candidates) from {}", e.evidence_file),
            String::new(),
            format!("{}{}", without_mark(&e.to), site(e, &e.evidence_file)),
        )
    }));
    for g in unknown {
        for part in g.entries.chunks(PER_LINE) {
            out.line(&format!("{}: {}", g.head, part.join(", ")));
        }
    }
    out.finish(commit, budget_tokens)
}

fn without_mark(id: &str) -> &str {
    id.strip_prefix("unresolved:").unwrap_or(id)
}

/// What is used, each thing once for each way it is known: at the first of its lines, with how
/// often. Every method of a class uses a function for itself.
fn used_once<'a>(uses: &[&'a (EdgeRec, NodeRec)]) -> Vec<(&'a (EdgeRec, NodeRec), usize)> {
    let mut found: Vec<(&(EdgeRec, NodeRec), usize)> = Vec::new();
    let mut at: HashMap<(EdgeType, String, &str), usize> = HashMap::new();
    for used in uses {
        let (e, n) = *used;
        let i = *at
            .entry((e.edge_type, provenance(&e.method, e.confidence), &n.id))
            .or_insert(found.len());
        let Some((first, times)) = found.get_mut(i) else {
            found.push((*used, 1));
            continue;
        };
        *times += 1;
        if (&e.evidence_file, e.start_line) < (&first.0.evidence_file, first.0.start_line) {
            *first = *used;
        }
    }
    found
}

/// One-hop neighbours in both directions with the edge type and provenance: first who uses the
/// thing, then what it uses. Each of the two has its share of the budget, so that a long list
/// does not take the place of the other. A table and a queue use nothing: there the lists are
/// the code that takes something out and the code that puts something in.
pub fn render_deps(d: &Deps, commit: &str, budget_tokens: usize) -> String {
    let mut out = Out::new(budget_tokens, &format!("# Dependencies of {}", describe(&d.node, true)));
    if let Some(line) = about_all(std::iter::once(&d.node).chain(&d.members)) {
        out.force(&line);
    }
    let home = file_of(&d.node);
    let parts = part_names(std::iter::once(&d.node).chain(&d.members));
    // Verified edges first, guesses last (stable within a tier): a list cut
    // for the budget drops what is least sure (after Gortex's tiered degrade).
    let tiered = |edges: Vec<&(EdgeRec, NodeRec)>, uses: bool| -> Vec<Group> {
        // A test that calls the node has a CALLS edge and a TESTED_BY edge for
        // the same call: it is listed once, as the test it is.
        let tests: BTreeSet<&str> = edges
            .iter()
            .filter(|(e, _)| e.edge_type == EdgeType::TestedBy)
            .map(|(_, n)| n.id.as_str())
            .collect();
        let mut sorted: Vec<&(EdgeRec, NodeRec)> = edges
            .iter()
            .copied()
            .filter(|(e, n)| e.edge_type != EdgeType::Calls || uses || !tests.contains(n.id.as_str()))
            .collect();
        sorted.sort_by_key(|(e, _)| match e.method.as_str() {
            method::STATIC => 0,
            method::INFERRED => 1,
            _ => 2,
        });
        let told = match uses {
            true => used_once(&sorted),
            false => sorted.into_iter().map(|user| (user, 1)).collect(),
        };
        grouped(told.into_iter().map(|((e, n), times)| {
            let unknown = e.method == method::UNRESOLVED;
            let file = if unknown { "" } else { file_of(n) };
            (
                under(e.edge_type.as_str(), file),
                provenance(&e.method, e.confidence),
                // What the node uses is used at a line of its own file.
                format!(
                    "{}{}{}",
                    if unknown {
                        without_mark(&n.name).to_string()
                    } else {
                        entry(n)
                    },
                    site(e, if uses { home } else { file }),
                    match times {
                        1 if uses => String::new(),
                        1 => part_used(&parts, if e.from == n.id { &e.to } else { &e.from }, Some(&d.node.id)),
                        _ => format!(" ({times} times)"),
                    }
                ),
            )
        }))
    };
    let (used_by_title, uses_title) = match d.node.label {
        NodeLabel::DbTable => ("## Read by ({n})", "## Written by ({n})".to_string()),
        NodeLabel::Queue => ("## Taken by ({n})", "## Sent by ({n})".to_string()),
        _ => (
            match parts.is_empty() {
                true => "## Used by ({n})",
                false => "## Used by ({n}), in brackets what of it",
            },
            match home {
                "" => "## Uses ({n})".to_string(),
                home => format!("## Uses ({{n}}), at lines of {home}"),
            },
        ),
    };
    // The table that a function writes depends on it, and still it is what the function uses.
    let is_filled = |(e, _): &&(EdgeRec, NodeRec)| matches!(e.edge_type, EdgeType::WritesTo | EdgeType::Publishes);
    let (filled, used_by): (Vec<_>, Vec<_>) = d.used_by.iter().partition(is_filled);
    let uses: Vec<_> = d.uses.iter().chain(filled).collect();
    let is_store = matches!(d.node.label, NodeLabel::DbTable | NodeLabel::Queue);
    if d.used_by.is_empty() && is_property(&d.node) {
        out.force("It is a property, and the graph does not know who reads it.");
    } else if d.uses.is_empty() && d.used_by.is_empty() && d.through_bases.callers.is_empty() {
        out.force("No edges in the graph.");
    }
    let mut beside = Vec::new();
    if d.same_name > 0 {
        beside.push(open_calls(d.same_name, &d.same_name_counts, &d.same_name_places));
    }
    if !d.through_bases.callers.is_empty() {
        let does = may_run_one_of(std::slice::from_ref(&d.node));
        beside.push(through_bases(&d.through_bases, does));
    }
    let used_by = section(used_by_title, tiered(used_by, false));
    let uses = section(&uses_title, tiered(uses, !is_store));
    let all = |lines: &[Line]| lines.iter().map(|l| l.cost).sum::<usize>();
    let always: usize = beside.iter().map(|line| count(line) + 1).sum();
    let room = shares(
        &[all(&used_by), all(&uses)],
        out.budget.remaining().saturating_sub(always),
    );
    out.lines(used_by, room[0]);
    beside.iter().for_each(|line| out.force(line));
    out.lines(uses, room[1]);
    out.finish(commit, budget_tokens)
}

/// How one result of an impact or a trace was reached: its chain, one stored
/// edge per line with the place it is written. `wanted` is a name as the answer
/// prints it, a qualified name or an id. `None` when nothing reached is called
/// that. Lines are left out from the end when they do not fit the budget.
fn render_chain(
    found: &[&Reached],
    way_to: impl Fn(&str) -> Vec<EdgeRec>,
    roots: &[NodeRec],
    wanted: &str,
    budget_tokens: usize,
) -> Option<String> {
    let wanted = wanted.trim().trim_matches('`');
    let tail = format!(".{wanted}");
    let r = found.iter().find(|r| {
        let n = &r.node;
        n.id == wanted || n.qualified_name == wanted || n.name == wanted || n.qualified_name.ends_with(&tail)
    })?;
    let mut names: HashMap<&str, String> = HashMap::new();
    for n in roots.iter().chain(found.iter().map(|r| &r.node)) {
        let name = entry(n);
        // The lines follow with the place; only the name is wanted here.
        let name = name
            .rsplit_once(' ')
            .filter(|(_, at)| at.starts_with(|c: char| c.is_ascii_digit()));
        names.insert(&n.id, name.map_or_else(|| entry(n), |(name, _)| name.to_string()));
    }
    let name = |id: &str| names.get(id).cloned().unwrap_or_else(|| id.to_string());
    let way = way_to(&r.node.id);
    let mut out = Out::new(
        budget_tokens,
        &format!("## How {} is reached ({} steps)", name(&r.node.id), way.len()),
    );
    for e in way {
        let mark = match e.method.as_str() {
            MAY_RUN => String::new(),
            how => provenance(how, e.confidence),
        };
        out.line(&format!(
            "{} {} {}{}{mark}",
            name(&e.from),
            verb(&e),
            name(&e.to),
            site(&e, "")
        ));
    }
    Some(out.text)
}

/// [`render_chain`] for one result of an impact.
pub fn render_impact_chain(i: &Impact, wanted: &str, budget_tokens: usize) -> Option<String> {
    let found: Vec<&Reached> = i
        .affected
        .iter()
        .chain(&i.tests)
        .chain(&i.tests_by_message)
        .chain(&i.test_helpers)
        .chain(&i.endpoints)
        .chain(&i.tables)
        .chain(&i.queues)
        .chain(&i.dependent_services)
        .chain(&i.between)
        .collect();
    let way_to = |id: &str| match i.ways.get(id) {
        Some(way) => way.iter().rev().cloned().collect(),
        None => chain_of(found.iter().copied(), id),
    };
    let roots: Vec<NodeRec> = i.targets.iter().chain(&i.members).cloned().collect();
    render_chain(&found, way_to, &roots, wanted, budget_tokens)
}

/// [`render_chain`] for one step of a trace.
pub fn render_trace_chain(t: &Trace, wanted: &str, budget_tokens: usize) -> Option<String> {
    let found: Vec<&Reached> = t.steps.iter().collect();
    let way_to = |id: &str| chain_of(found.iter().copied(), id);
    render_chain(&found, way_to, std::slice::from_ref(&t.root), wanted, budget_tokens)
}
