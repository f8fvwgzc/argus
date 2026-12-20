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
use crate::names::{display_name, local_name};
use crate::ontology::relation;
use crate::pack::{commit_line, provenance, resource_line, symbol_line};
use crate::traverse::{chain_of, Deps, Impact, Reached, Trace};
use argus_core::{method, EdgeRec, EdgeType, NodeLabel, NodeRec};
use std::collections::{BTreeSet, HashMap};

/// Entries on one line. A longer group goes on in a line of its own with the
/// path again, so that a small budget drops a few entries and not all of them.
const PER_LINE: usize = 8;
/// Targets named in the title of an impact.
const TITLE_NAMES: usize = 8;

/// Lines are added while they fit; the closing lines always fit.
struct Out {
    text: String,
    budget: Budget,
    dropped: usize,
    /// Entries on the dropped lines.
    entries: usize,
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

impl Out {
    fn new(budget_tokens: usize, title: &str) -> Out {
        let mut out = Out {
            text: String::new(),
            budget: Budget::new(budget_tokens),
            dropped: 0,
            entries: 0,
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
        if self.budget.take(count(line) + 1) {
            self.text.push_str(line);
            self.text.push('\n');
        } else {
            self.dropped += 1;
        }
    }

    /// A title with the number of entries, and the groups that fit.
    fn section(&mut self, title: &str, groups: Vec<Group>) {
        let total: usize = groups.iter().map(|g| g.entries.len()).sum();
        if total == 0 {
            return;
        }
        self.line(&title.replacen("{n}", &total.to_string(), 1));
        for g in groups {
            for part in g.entries.chunks(PER_LINE) {
                let before = self.dropped;
                self.line(&format!("{}{}: {}", g.head, g.mark, part.join(", ")));
                if self.dropped > before {
                    self.entries += part.len();
                }
            }
        }
    }

    fn finish(mut self, commit: &str, limit: usize) -> String {
        if self.dropped > 0 {
            self.text.push_str(&format!(
                "{} line(s) not shown{}. Ask with a budget of about {} tokens to see all.\n",
                self.dropped,
                if self.entries > self.dropped {
                    format!(" ({} entries)", self.entries)
                } else {
                    String::new()
                },
                limit * 2
            ));
        }
        self.text.push_str(&commit_line(commit));
        self.text
    }
}

/// A node as the subject of an answer: where it is, what it is, and its
/// signature and the first line of its doc when `full`.
fn describe(n: &NodeRec, full: bool) -> String {
    if n.label != NodeLabel::Symbol {
        return resource_line(n);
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
fn entry(n: &NodeRec) -> String {
    if n.label != NodeLabel::Symbol {
        return resource_line(n);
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

/// The file of a symbol; a resource belongs to no one file.
fn file_of(n: &NodeRec) -> &str {
    if n.label == NodeLabel::Symbol {
        &n.file_path
    } else {
        ""
    }
}

/// ` at 12` when the line lies in `file`, ` at path:12` when it does not.
fn site(e: &EdgeRec, file: &str) -> String {
    if e.evidence_file.is_empty() {
        String::new()
    } else if e.evidence_file == file {
        format!(" at {}", e.start_line)
    } else {
        format!(" at {}:{}", e.evidence_file, e.start_line)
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
/// direct neighbour's call: further away the place is not one of the target's.
fn by_hop<'a>(list: impl Iterator<Item = &'a Reached>, sites: bool) -> Vec<Group> {
    grouped(list.map(|r| {
        let file = file_of(&r.node);
        (
            under(&format!("hop {}", r.hops), file),
            provenance(&r.method, r.confidence),
            format!(
                "{}{}",
                entry(&r.node),
                if sites && r.hops == 1 {
                    site(&r.via, file)
                } else {
                    String::new()
                }
            ),
        )
    }))
}

/// Who is affected by a change, nearest first, tests and resources apart.
pub fn render_impact(i: &Impact, commit: &str, budget_tokens: usize) -> String {
    // `a.py: f, g; table orders`: a path once for all targets in it.
    let mut title = String::new();
    let mut file = "";
    for n in i.targets.iter().take(TITLE_NAMES) {
        let (here, name) = (file_of(n), display_name(n));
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
            _ => resource_line(n),
        });
    }
    if i.targets.len() > TITLE_NAMES {
        title.push_str(&format!(" and {} more", i.targets.len() - TITLE_NAMES));
    }
    let mut out = Out::new(budget_tokens, &format!("# Impact of changing {title}"));
    out.force(&format!(
        "{} symbol(s) affected in {} file(s), {} service(s); {} test(s).",
        i.affected.len(),
        i.files.len(),
        i.services.len(),
        i.tests.len()
    ));
    if i.unresolved_edges > 0 || i.inferred_paths > 0 {
        out.force(&format!(
            "Not verified: {} unresolved edge(s) near the targets, {} affected symbol(s) reached only by a name match.",
            i.unresolved_edges, i.inferred_paths
        ));
    }
    if i.same_name > 0 {
        let names: BTreeSet<&str> = i.same_name_places.iter().map(|p| p.name.as_str()).collect();
        let names: Vec<String> = names.iter().map(|n| format!("`{n}`")).collect();
        let places: Vec<String> = i
            .same_name_places
            .iter()
            .map(|p| format!("{}:{}", p.path, p.line))
            .collect();
        out.force(&format!(
            "{} more call(s) name {} and their target is not known: {}{}",
            i.same_name,
            names.join(", "),
            places.join(", "),
            if i.same_name > places.len() { ", ..." } else { "" }
        ));
    }
    out.section("## Affected code ({n})", by_hop(i.affected.iter(), true));
    out.section("## Tests to run ({n})", by_hop(i.tests.iter(), false));
    let resources = i.endpoints.iter().chain(&i.tables).chain(&i.queues);
    out.section("## APIs, tables and queues ({n})", by_hop(resources, false));
    out.section(
        "## Services that depend on it ({n})",
        by_hop(i.dependent_services.iter(), false),
    );
    if !i.services.is_empty() {
        out.line(&format!("services: {}", i.services.join(", ")));
    }
    if i.truncated {
        out.line("The walk stopped at the node limit; more may be affected.");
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
    if t.steps.is_empty() {
        out.force("No steps found in the graph.");
    }
    let steps = grouped(t.steps.iter().map(|r| {
        let file = file_of(&r.node);
        let written = r.via.evidence_file.as_str();
        let mut head = under(&format!("hop {}", r.hops), file);
        // The line of an entry is one of the calling file, named once.
        if !written.is_empty() && written != file {
            head.push_str(&format!(" from {written}"));
        }
        (
            head,
            provenance(&r.method, r.confidence),
            format!("{}{}", entry(&r.node), site(&r.via, written)),
        )
    }));
    for g in steps {
        for part in g.entries.chunks(PER_LINE) {
            out.line(&format!("{}{}: {}", g.head, g.mark, part.join(", ")));
        }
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
    if t.truncated {
        out.line("The walk stopped at the node limit.");
    }
    out.finish(commit, budget_tokens)
}

fn without_mark(id: &str) -> &str {
    id.strip_prefix("unresolved:").unwrap_or(id)
}

/// One-hop neighbours in both directions with the edge type and provenance.
pub fn render_deps(d: &Deps, commit: &str, budget_tokens: usize) -> String {
    let mut out = Out::new(budget_tokens, &format!("# Dependencies of {}", describe(&d.node, true)));
    let home = file_of(&d.node);
    // Verified edges first, guesses last (stable within a tier): a list cut
    // for the budget drops what is least sure (after Gortex's tiered degrade).
    let tiered = |edges: &[(EdgeRec, NodeRec)], uses: bool| -> Vec<Group> {
        // A test that calls the node has a CALLS edge and a TESTED_BY edge for
        // the same call: it is listed once, as the test it is.
        let tests: BTreeSet<&str> = edges
            .iter()
            .filter(|(e, _)| e.edge_type == EdgeType::TestedBy)
            .map(|(_, n)| n.id.as_str())
            .collect();
        let mut sorted: Vec<&(EdgeRec, NodeRec)> = edges
            .iter()
            .filter(|(e, n)| e.edge_type != EdgeType::Calls || uses || !tests.contains(n.id.as_str()))
            .collect();
        sorted.sort_by_key(|(e, _)| match e.method.as_str() {
            method::STATIC => 0,
            method::INFERRED => 1,
            _ => 2,
        });
        grouped(sorted.into_iter().map(|(e, n)| {
            let unknown = e.method == method::UNRESOLVED;
            let file = if unknown { "" } else { file_of(n) };
            (
                under(e.edge_type.as_str(), file),
                provenance(&e.method, e.confidence),
                // What the node uses is used at a line of its own file.
                format!(
                    "{}{}",
                    if unknown {
                        without_mark(&n.name).to_string()
                    } else {
                        entry(n)
                    },
                    site(e, if uses { home } else { file })
                ),
            )
        }))
    };
    let uses = if home.is_empty() {
        "## Uses ({n})".to_string()
    } else {
        format!("## Uses ({{n}}), at lines of {home}")
    };
    out.section(&uses, tiered(&d.uses, true));
    out.section("## Used by ({n})", tiered(&d.used_by, false));
    if d.uses.is_empty() && d.used_by.is_empty() {
        out.force("No edges in the graph.");
    }
    out.finish(commit, budget_tokens)
}

/// How one result of an impact or a trace was reached: its chain, one stored
/// edge per line with the place it is written. `wanted` is a name as the answer
/// prints it, a qualified name or an id. `None` when nothing reached is called
/// that. Lines are left out from the end when they do not fit the budget.
fn render_chain(found: &[&Reached], roots: &[NodeRec], wanted: &str, budget_tokens: usize) -> Option<String> {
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
    let mut out = Out::new(
        budget_tokens,
        &format!("## How {} is reached ({} steps)", name(&r.node.id), r.hops),
    );
    for e in chain_of(found.iter().copied(), &r.node.id) {
        out.line(&format!(
            "{} {} {}{}{}",
            name(&e.from),
            relation(e.edge_type).verb,
            name(&e.to),
            site(&e, ""),
            provenance(&e.method, e.confidence)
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
        .chain(&i.endpoints)
        .chain(&i.tables)
        .chain(&i.queues)
        .chain(&i.dependent_services)
        .collect();
    render_chain(&found, &i.targets, wanted, budget_tokens)
}

/// [`render_chain`] for one step of a trace.
pub fn render_trace_chain(t: &Trace, wanted: &str, budget_tokens: usize) -> Option<String> {
    let found: Vec<&Reached> = t.steps.iter().collect();
    render_chain(&found, std::slice::from_ref(&t.root), wanted, budget_tokens)
}
