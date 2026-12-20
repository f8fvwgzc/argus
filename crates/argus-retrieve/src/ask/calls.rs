//! What a thing calls or uses.

use super::answers::*;
use super::forms::Form;
use super::links::{is_common, is_open};
use super::{count_of, first_of, holds_members, named, Answer, Asking, Row, Subject};
use crate::names::display_name;
use crate::ontology::{relation, Certainty};
use anyhow::Result;
use argus_core::{kind, Direction, EdgeRec, EdgeType, NodeLabel, NodeRec};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use NodeLabel::{ApiEndpoint, Symbol};

/// Names Python has without an import, which repositories like to use for
/// methods as well.
pub(super) const PYTHON_OWN: [&str; 24] = [
    "all", "any", "bytes", "compile", "dict", "dir", "eval", "exec", "filter", "format", "hash", "help", "id", "input",
    "iter", "list", "map", "max", "min", "next", "open", "set", "sum", "type",
];

pub(super) fn calls(a: &mut Asking, form: Form, x: &Subject) -> Result<Answer> {
    // An endpoint runs its handler: what is asked is what that calls.
    let mut starts: Vec<NodeRec> = x.parts.clone();
    if x.node.label == ApiEndpoint {
        let handlers = a.store.edges(&x.ids(), &[EdgeType::ExposesApi], Direction::In)?;
        starts = a
            .nodes(handlers.iter().map(|e| e.from.clone()))?
            .into_values()
            .collect();
        starts.sort_by(|a, b| a.id.cmp(&b.id));
        a.note(format!(
            "{} is handled by {}; this is what the handler calls.",
            x.name(),
            first_of(&told_apart(&starts.iter().collect::<Vec<_>>(), &x.node), HEADLINE_NAMES)
        ));
    }
    let ids: Vec<String> = starts.iter().map(|n| n.id.clone()).collect();
    let own: HashSet<&String> = if x.is_whole() {
        ids.iter().collect()
    } else {
        HashSet::new()
    };
    let mut edges: Vec<EdgeRec> = a
        .store
        .edges(
            &ids,
            &[
                EdgeType::Calls,
                EdgeType::References,
                EdgeType::Inherits,
                EdgeType::Implements,
                EdgeType::CallsApi,
                EdgeType::ReadsFrom,
                EdgeType::WritesTo,
                EdgeType::Publishes,
                EdgeType::Consumes,
                EdgeType::Imports,
            ],
            Direction::Out,
        )?
        .into_iter()
        .filter(|e| !own.contains(&e.to))
        .collect();
    edges.sort_by(|a, b| {
        (&a.evidence_file, a.start_line, a.edge_type, &a.to, &a.from).cmp(&(
            &b.evidence_file,
            b.start_line,
            b.edge_type,
            &b.to,
            &b.from,
        ))
    });
    let mut nodes = a.nodes(edges.iter().flat_map(|e| [e.from.clone(), e.to.clone()]))?;
    nodes.extend(starts.iter().map(|n| (n.id.clone(), n.clone())));
    let called: HashSet<(&str, &str)> = edges
        .iter()
        .filter(|e| e.edge_type == EdgeType::Calls)
        .map(|e| (e.from.as_str(), e.to.as_str()))
        .collect();
    let pick = |types: &[EdgeType]| -> Vec<EdgeRec> {
        edges
            .iter()
            .filter(|e| types.contains(&e.edge_type) && !is_open(&e.method))
            .filter(|e| e.edge_type != EdgeType::References || !called.contains(&(e.from.as_str(), e.to.as_str())))
            .cloned()
            .collect()
    };
    let to = |e: &EdgeRec| e.to.clone();
    let direct = a.edge_rows(&pick(&[EdgeType::Calls]), &nodes, to);
    let resources = a.edge_rows(
        &pick(&[
            EdgeType::CallsApi,
            EdgeType::ReadsFrom,
            EdgeType::WritesTo,
            EdgeType::Publishes,
            EdgeType::Consumes,
        ]),
        &nodes,
        to,
    );
    let naming = a.edge_rows(
        &pick(&[
            EdgeType::References,
            EdgeType::Inherits,
            EdgeType::Implements,
            EdgeType::Imports,
        ]),
        &nodes,
        to,
    );
    // Calls without a known target, kept as unresolved edges...
    let mut open: Vec<Row> = Vec::new();
    let mut listed: HashSet<(String, String)> = HashSet::new(); // (caller, name)
    for e in edges.iter().filter(|e| is_open(&e.method)) {
        let name = e.to.strip_prefix("unresolved:").unwrap_or(&e.to).to_string();
        let caller = nodes.get(&e.from).map(display_name).unwrap_or_default();
        listed.insert((e.from.clone(), name.clone()));
        open.push(Row {
            text: format!("{caller} {} {name}, target not known", relation(e.edge_type).verb),
            name,
            path: e.evidence_file.clone(),
            line: e.start_line,
            end_line: e.end_line,
            via: format!("{}, target not known", relation(e.edge_type).verb),
            chain: Vec::new(),
            id: String::new(),
        });
    }
    // ...and those that gave no edge: a name of this repository on an object
    // of unknown type, or a name that is defined elsewhere.
    let sites = a.store.calls_made_by(&ids, 20_000)?;
    let linked: HashSet<(String, String)> = edges
        .iter()
        .filter(|e| e.edge_type == EdgeType::Calls && !is_open(&e.method))
        .filter_map(|e| Some((e.from.clone(), nodes.get(&e.to)?.name.clone())))
        .collect();
    let lines: HashSet<(String, i64)> = edges
        .iter()
        .filter(|e| !is_open(&e.method))
        .map(|e| (e.from.clone(), e.start_line))
        .collect();
    let inner: HashSet<(String, String)> = if own.is_empty() {
        HashSet::new()
    } else {
        a.store
            .edges(&ids, &[EdgeType::Calls], Direction::Out)?
            .into_iter()
            .filter(|e| own.contains(&e.to))
            .filter_map(|e| {
                let name = starts.iter().find(|n| n.id == e.to)?.name.clone();
                Some((e.from, name))
            })
            .collect()
    };
    let loose: Vec<_> = sites
        .iter()
        .filter(|s| {
            let key = (s.caller_id.clone(), s.name.clone());
            !listed.contains(&key) && !linked.contains(&key) && !inner.contains(&key)
        })
        .collect();
    let names: BTreeSet<String> = loose.iter().map(|s| s.name.clone()).collect();
    let names: Vec<String> = names.into_iter().collect();
    let mut here: HashSet<(String, &'static str)> = HashSet::new();
    for n in a.store.symbols_named(&names, 20_000)? {
        if !matches!(n.kind.as_str(), kind::SECTION | kind::DOCUMENT | kind::MODULE) && !n.is_test {
            here.insert((n.name.clone(), super::links::family(&n.file_path)));
        }
    }
    let mut elsewhere: BTreeMap<String, usize> = BTreeMap::new();
    let mut common: BTreeSet<String> = BTreeSet::new();
    let mut seen: HashSet<(String, String)> = HashSet::new();
    for s in loose {
        // The line already gave a link under another name (an import with `as`).
        let renamed = lines.contains(&(s.caller_id.clone(), s.line)) && s.receiver.is_empty();
        if renamed {
            continue;
        }
        // `list(x)` in Python is the language's own, whatever else has the name.
        let builtin = s.receiver.is_empty() && s.file_path.ends_with(".py") && PYTHON_OWN.contains(&s.name.as_str());
        let fits = !builtin && here.contains(&(s.name.clone(), super::links::family(&s.file_path)));
        let written = if s.receiver.is_empty() {
            s.name.clone()
        } else {
            format!("{}.{}", s.receiver, s.name)
        };
        if fits && !is_common(&s.file_path, &s.name) {
            if seen.insert((s.caller_id.clone(), s.name.clone())) {
                open.push(Row {
                    text: format!(
                        "{} calls {written}, which was not linked",
                        nodes.get(&s.caller_id).map(display_name).unwrap_or_default()
                    ),
                    name: s.name.clone(),
                    path: s.file_path.clone(),
                    line: s.line,
                    end_line: s.line,
                    via: "calls, target not known".into(),
                    ..Row::default()
                });
            }
        } else {
            if fits {
                common.insert(s.name.clone());
            }
            *elsewhere.entry(written).or_default() += 1;
        }
    }
    open.sort_by(|a, b| (&a.path, a.line, &a.text).cmp(&(&b.path, b.line, &b.text)));
    if !elsewhere.is_empty() {
        let total: usize = elsewhere.values().sum();
        a.note(format!(
            "{} to names that no link leads to, mostly library code: {}.",
            count_of(total, "call goes", "calls go"),
            named(elsewhere.keys().cloned(), 12)
        ));
    }
    if !common.is_empty() {
        a.note(format!(
            "This repository also defines {}; a call of such a common name on an object of unknown type is not linked.",
            named(common.iter().cloned(), 6)
        ));
    }
    if x.node.label == Symbol && !holds_members(&x.node) {
        let inside = format!("{}.", x.node.qualified_name);
        let nested = a
            .store
            .symbols_of_file(&x.node.file_path)?
            .iter()
            .filter(|n| n.qualified_name.starts_with(&inside))
            .count();
        if nested > 0 {
            a.note(format!(
                "{} inside it; what {} is not listed here.",
                count_of(nested, "function is defined", "functions are defined"),
                if nested == 1 { "that one calls" } else { "those call" }
            ));
        }
    }
    let all: Vec<(Certainty, Row)> = direct.iter().chain(&resources).chain(&naming).cloned().collect();
    let called = told(&direct, &nodes, &x.node);
    let unsure = !open.is_empty() || !common.is_empty() || a.stopped;
    let list = |n: &[String]| first_of(n, HEADLINE_NAMES);
    let things = ("thing of this repository", "things of this repository");
    let mut headline = match (called.certain.len(), called.maybe.len()) {
        (0, 0) => format!("The graph knows no call from {} to code of this repository.", x.name()),
        (0, m) => format!(
            "{} may call {}, matched by name only: {}.",
            x.name(),
            count_of(m, things.0, things.1),
            list(&called.maybe)
        ),
        (c, m) => format!(
            "{} calls {}: {}.{}",
            x.name(),
            at_least(c, things.0, things.1, unsure || m > 0),
            list(&called.certain),
            if m > 0 {
                format!(
                    " {} be called, matched by name only: {}.",
                    count_of(m, "more may", "more may"),
                    list(&called.maybe)
                )
            } else {
                String::new()
            }
        ),
    };
    let used = told(&resources, &nodes, &x.node);
    if !used.certain.is_empty() {
        headline.push_str(&format!(" It also uses {}.", list(&used.certain)));
    }
    if !used.maybe.is_empty() {
        headline.push_str(&format!(
            " It may also use {}, matched by name only.",
            list(&used.maybe)
        ));
    }
    if !open.is_empty() {
        headline.push_str(&format!(
            " The target of {} is not known.",
            count_of(open.len(), "more call", "more calls")
        ));
    }
    let mut groups = a.groups("Calls", direct);
    groups.extend(a.groups("Endpoints, tables and queues", resources));
    groups.extend(a.groups("Names without calling", naming));
    groups.push(a.group("Calls whose target is not known", Certainty::Unknown, open));
    if !all.is_empty() {
        a.note("Each target is listed once for each caller, with its first line.");
    }
    a.language_note(&x.node);
    a.finish(
        form,
        format!(
            "What {} {}",
            introduced(&x.node),
            if form == Form::Calls { "calls" } else { "depends on" }
        ),
        headline,
        groups,
    )
}
