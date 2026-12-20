//! Who calls or uses a thing.

use super::answers::*;
use super::forms::Form;
use super::links::is_open;
use super::{count_of, edge_row, first_of, holds_members, steps, Answer, Asking, Row, Subject};
use crate::names::{display_name, ANY};
use crate::ontology::{relation, Bounds, Certainty, Derived, Given, Rule};
use anyhow::Result;
use argus_core::{kind, Direction, EdgeRec, EdgeType, NodeLabel, NodeRec};
use std::collections::{BTreeSet, HashMap, HashSet};
use NodeLabel::{ApiEndpoint, File, Symbol};

/// The links of a symbol or a file from outside itself.
pub(super) struct Uses {
    edges: Vec<EdgeRec>,
    nodes: HashMap<String, NodeRec>,
}

impl Asking<'_> {
    pub(super) fn uses_of(&mut self, x: &Subject) -> Result<Uses> {
        let own: HashSet<String> = if x.is_whole() {
            x.ids().into_iter().collect()
        } else {
            HashSet::new()
        };
        let types = [
            EdgeType::Calls,
            EdgeType::References,
            EdgeType::Inherits,
            EdgeType::Implements,
            EdgeType::Imports,
        ];
        let mut edges: Vec<EdgeRec> = self
            .store
            .edges(&x.ids(), &types, Direction::In)?
            .into_iter()
            .filter(|e| !own.contains(&e.from) && !is_open(&e.method))
            .collect();
        edges.sort_by(|a, b| {
            (&a.evidence_file, a.start_line, a.edge_type, &a.from, &a.to).cmp(&(
                &b.evidence_file,
                b.start_line,
                b.edge_type,
                &b.from,
                &b.to,
            ))
        });
        let nodes = self.nodes(edges.iter().flat_map(|e| [e.from.clone(), e.to.clone()]))?;
        Ok(Uses { edges, nodes })
    }

    /// Who gets to X by a request to an endpoint it handles or a message on a
    /// queue it consumes, as rows with their chain.
    pub(super) fn through_endpoints(&mut self, x: &Subject) -> Result<(Rated, HashMap<String, NodeRec>)> {
        let bounds = Bounds {
            steps: 2,
            ..self.bounds(Rule::FlowsTo)
        };
        let handled = self
            .store
            .edges(&x.ids(), &[EdgeType::ExposesApi, EdgeType::Consumes], Direction::Out)?;
        if handled.is_empty() {
            return Ok((Vec::new(), HashMap::new()));
        }
        let found = crate::ontology::explore(self.store, Rule::FlowsTo, &x.ids(), Given::To, &bounds)?;
        let facts: Vec<Derived> = found
            .facts
            .into_iter()
            .filter(|f| {
                f.premises
                    .last()
                    .is_some_and(|p| matches!(p.edge_type, EdgeType::ExposesApi | EdgeType::Consumes))
            })
            .collect();
        let checked = crate::ontology::check_all(&facts, self.store)?;
        let nodes = self.nodes(facts.iter().flat_map(|f| {
            f.nodes()
                .unwrap_or_default()
                .into_iter()
                .map(str::to_string)
                .collect::<Vec<_>>()
        }))?;
        let mut rows = Vec::new();
        for (f, _) in facts.iter().zip(checked).filter(|(_, ok)| ok.is_ok()) {
            let (Some(from), Some(first)) = (nodes.get(&f.from), f.premises.first()) else {
                continue;
            };
            let row = if f.premises.len() == 1 {
                Row {
                    text: format!(
                        "{} runs {}",
                        display_name(from),
                        nodes.get(&f.to).map(display_name).unwrap_or_default()
                    ),
                    via: relation(first.edge_type).inverse.to_string(),
                    ..edge_row(first, from, &nodes)
                }
            } else {
                Row {
                    chain: steps(f, &nodes),
                    ..edge_row(first, from, &nodes)
                }
            };
            rows.push((f.certainty, row));
        }
        Ok((rows, nodes))
    }

    /// Methods of the same name in types that this one extends or implements,
    /// and in types that extend or implement it.
    pub(super) fn same_method(&mut self, x: &NodeRec, up: bool) -> Result<Vec<NodeRec>> {
        if x.label != Symbol || x.kind != kind::METHOD {
            return Ok(Vec::new());
        }
        let Some((owner, _)) = x.qualified_name.rsplit_once('.') else {
            return Ok(Vec::new());
        };
        let Some(class) = self
            .store
            .symbols_of_file(&x.file_path)?
            .into_iter()
            .find(|n| n.qualified_name == owner && n.kind != kind::MODULE)
        else {
            return Ok(Vec::new());
        };
        let mut seen: BTreeSet<String> = BTreeSet::from([class.id.clone()]);
        let mut frontier = vec![class.id];
        let mut out = Vec::new();
        for _ in 0..6 {
            let dir = if up { Direction::Out } else { Direction::In };
            let next: BTreeSet<String> = self
                .store
                .edges(&frontier, &[EdgeType::Inherits, EdgeType::Implements], dir)?
                .into_iter()
                .filter(|e| !is_open(&e.method))
                .map(|e| if up { e.to } else { e.from })
                .filter(|id| seen.insert(id.clone()))
                .collect();
            if next.is_empty() {
                break;
            }
            frontier = next.into_iter().collect();
            for class in self.store.nodes(&frontier)? {
                let wanted = format!("{}.{}", class.qualified_name, x.name);
                out.extend(
                    self.store
                        .symbols_of_file(&class.file_path)?
                        .into_iter()
                        .filter(|n| n.qualified_name == wanted),
                );
            }
        }
        out.sort_by(|a, b| (&a.qualified_name, &a.id).cmp(&(&b.qualified_name, &b.id)));
        Ok(out)
    }
}

pub(super) fn callers(a: &mut Asking, x: &Subject) -> Result<Answer> {
    let uses = a.uses_of(x)?;
    let is_test = |e: &EdgeRec| uses.nodes.get(&e.from).is_some_and(|n| n.is_test);
    let pick = |test: bool, types: &[EdgeType]| -> Vec<EdgeRec> {
        uses.edges
            .iter()
            .filter(|e| is_test(e) == test && types.contains(&e.edge_type))
            .cloned()
            .collect()
    };
    let from = |e: &EdgeRec| e.from.clone();
    let whole = x.node.label == File;
    let calls = a.edge_rows(&pick(false, &[EdgeType::Calls]), &uses.nodes, from);
    let called: HashSet<(String, String)> = uses
        .edges
        .iter()
        .filter(|e| e.edge_type == EdgeType::Calls)
        .map(|e| (e.from.clone(), e.to.clone()))
        .collect();
    // A call also names what it calls; it is listed once.
    let mut naming = pick(
        false,
        &[
            EdgeType::References,
            EdgeType::Inherits,
            EdgeType::Implements,
            EdgeType::Imports,
        ],
    );
    naming.retain(|e| e.edge_type != EdgeType::References || !called.contains(&(e.from.clone(), e.to.clone())));
    let names = a.edge_rows(&naming, &uses.nodes, from);
    let mut testing = pick(
        true,
        &[
            EdgeType::Calls,
            EdgeType::References,
            EdgeType::Inherits,
            EdgeType::Implements,
            EdgeType::Imports,
        ],
    );
    testing.retain(|e| e.edge_type != EdgeType::References || !called.contains(&(e.from.clone(), e.to.clone())));
    let mut tests = a.edge_rows(&testing, &uses.nodes, from);
    let (through, through_nodes) = a.through_endpoints(x)?;
    let (by_tests, through): (Rated, Rated) = through
        .into_iter()
        .partition(|(_, r)| through_nodes.get(&r.id).is_some_and(|n| n.is_test));
    tests.extend(by_tests);

    let known: HashSet<String> = uses
        .edges
        .iter()
        .filter(|e| e.edge_type != EdgeType::Imports)
        .map(|e| e.from.clone())
        .chain(if x.is_whole() { x.ids() } else { Vec::new() })
        .collect();
    let unknown = a.unknown_uses(x, &known, |_, _| true)?;
    let mut groups = Vec::new();
    groups.extend(a.groups(if whole { "Calls into it" } else { "Callers" }, calls.clone()));
    groups.extend(a.groups(
        if whole {
            "Files that import it and code that names it"
        } else {
            "Names it without calling it"
        },
        names.clone(),
    ));
    groups.extend(a.groups("Through an endpoint or a queue", through.clone()));
    groups.extend(a.groups("In tests", tests.clone()));
    // A call of the method of a base type may run this one.
    let bases = a.same_method(&x.node, true)?;
    let mut base_calls = 0;
    if !bases.is_empty() {
        let ids: Vec<String> = bases.iter().map(|n| n.id.clone()).collect();
        let edges: Vec<EdgeRec> = a
            .store
            .edges(&ids, &[EdgeType::Calls], Direction::In)?
            .into_iter()
            .filter(|e| !is_open(&e.method))
            .collect();
        let nodes = a.nodes(edges.iter().flat_map(|e| [e.from.clone(), e.to.clone()]))?;
        let rows: Vec<Row> = a.edge_rows(&edges, &nodes, from).into_iter().map(|(_, r)| r).collect();
        base_calls = rows.len();
        groups.push(a.group(
            "Calls of the same method of a base type, which may run this one",
            Certainty::Unknown,
            rows,
        ));
    }
    let open = unknown.any() || base_calls > 0 || a.stopped;
    groups.extend(unknown.groups.iter().cloned());

    let everyone: Vec<(Certainty, Row)> = calls
        .iter()
        .chain(&names)
        .chain(&tests)
        .chain(&through)
        .cloned()
        .collect();
    let nodes: HashMap<String, NodeRec> = uses
        .nodes
        .iter()
        .chain(&through_nodes)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    let found = told(&everyone, &nodes, &x.node);
    let only_calls = names.is_empty() && !whole;
    let mut headline = verdict(
        &x.name(),
        if only_calls {
            ("caller", "callers")
        } else {
            ("user", "users")
        },
        &found,
        open,
        if only_calls { "caller of" } else { "use of" },
    );
    // Both are numbers of things: a test of the name of a production function
    // is not that function.
    let in_tests = told(&tests, &nodes, &x.node).len();
    let total = found.len();
    if in_tests > 0 {
        headline.push_str(&match (in_tests, total) {
            (_, 1) => " It is in a test.".to_string(),
            (t, all) if t == all => " All of them are in tests.".to_string(),
            (t, _) => format!(" {} in tests.", count_of(t, "of them is", "of them are")),
        });
    }
    headline.push_str(&unknown.sentence(total > 0));
    headline.push_str(&a.note_outside_callers(&x.node, open || total > 0)?);
    if base_calls > 0 {
        headline.push_str(&format!(
            " {} the same method of a base type and may run this one.",
            count_of(base_calls, "call is of", "calls are of")
        ));
    }
    if total > 0 {
        a.note("Each user is listed once for each thing it uses, with its first line.");
    }
    if holds_members(&x.node) {
        a.note("Uses inside the class itself are not listed.");
    } else if whole {
        a.note("Uses inside the file itself are not listed.");
    }
    a.finish(
        Form::Callers,
        format!("Who calls or uses {}", introduced(&x.node)),
        headline,
        groups,
    )
}

/// Where the graph's requests come from, and where a caller can be that it lacks.
const REQUESTS_KNOWN: &str =
    "A request is read where its address is written in the call of a client the readers know (`fetch`, axios, \
     `useSWR`, requests and the usual ones of the other languages). One whose address comes from another file \
     or a function, one that a function of the project sends (`api(\"/orders\")`), and all in `.svelte`, `.vue` and \
     `.astro` files are not in the graph.";

/// Who handles an endpoint and who sends requests to it.
pub(super) fn requests(a: &mut Asking, x: &Subject) -> Result<Answer> {
    let edges = a
        .store
        .edges(&x.ids(), &[EdgeType::ExposesApi, EdgeType::CallsApi], Direction::In)?;
    let nodes = a.nodes(edges.iter().flat_map(|e| [e.from.clone(), e.to.clone()]))?;
    let pick = |t: EdgeType, test: Option<bool>| -> Vec<EdgeRec> {
        edges
            .iter()
            .filter(|e| e.edge_type == t)
            .filter(|e| test.is_none_or(|t| nodes.get(&e.from).is_some_and(|n| n.is_test) == t))
            .cloned()
            .collect()
    };
    let from = |e: &EdgeRec| e.from.clone();
    let handlers = a.edge_rows(&pick(EdgeType::ExposesApi, None), &nodes, from);
    let senders = a.edge_rows(&pick(EdgeType::CallsApi, Some(false)), &nodes, from);
    let tests = a.edge_rows(&pick(EdgeType::CallsApi, Some(true)), &nodes, from);
    let open = a.open_requests(&[&x.node])?;
    let all: Vec<(Certainty, Row)> = senders.iter().chain(&tests).cloned().collect();
    let by = told(&handlers, &nodes, &x.node);
    let mut headline = String::new();
    for (names, how) in [(&by.certain, "is"), (&by.maybe, "may be")] {
        if !names.is_empty() {
            headline.push_str(&format!(
                "{} {how} handled by {}. ",
                x.name(),
                first_of(names, HEADLINE_NAMES)
            ));
        }
    }
    headline.push_str(&verdict(
        &x.name(),
        ("caller", "callers"),
        &told(&all, &nodes, &x.node),
        true,
        "caller of",
    ));
    if !open.is_empty() {
        headline.push_str(&format!(
            " {} an address that could be this endpoint.",
            count_of(open.len(), "more request goes to", "more requests go to")
        ));
    }
    let mut groups = a.groups("Handled by", handlers);
    groups.extend(a.groups("Sends requests to it", senders));
    groups.extend(a.groups("In tests", tests));
    groups.push(a.group("Requests whose endpoint is not known", Certainty::Unknown, open));
    a.note(REQUESTS_KNOWN);
    a.note("Callers outside this repository are not in the graph.");
    a.finish(
        Form::Callers,
        format!("Who calls {}", introduced(&x.node)),
        headline,
        groups,
    )
}

impl Asking<'_> {
    /// Requests to an address the graph could not match, that share the method
    /// and the last fixed part of the path with one of `endpoints`.
    pub(super) fn open_requests(&mut self, endpoints: &[&NodeRec]) -> Result<Vec<Row>> {
        let last = |route: &str| {
            route
                .split('/')
                .rfind(|s| !s.is_empty() && !s.contains('{'))
                .map(str::to_string)
        };
        let wanted: Vec<(&str, String)> = endpoints
            .iter()
            .filter_map(|e| Some((e.name.as_str(), last(&e.qualified_name)?)))
            .collect();
        if wanted.is_empty() {
            return Ok(Vec::new());
        }
        let open: Vec<String> = self
            .store
            .nodes_by_label(ApiEndpoint, 100_000)?
            .into_iter()
            .filter(|n| n.kind == kind::UNRESOLVED)
            .filter(|n| {
                let (verb, route) = n.name.split_once(' ').unwrap_or(("", &n.name));
                let end = last(route);
                wanted.iter().any(|(name, part)| {
                    let of = name.split_once(' ').map_or("", |(of, _)| of);
                    let agree = verb.is_empty() || verb == ANY || of == ANY || name.starts_with(verb);
                    end.as_ref() == Some(part) && agree
                })
            })
            .map(|n| n.id)
            .collect();
        let edges = self.store.edges(&open, &[EdgeType::CallsApi], Direction::In)?;
        let nodes = self.nodes(edges.iter().map(|e| e.from.clone()))?;
        Ok(self
            .edge_rows(&edges, &nodes, |e| e.from.clone())
            .into_iter()
            .map(|(_, r)| r)
            .collect())
    }
}
