//! Who calls or uses a thing.

use super::answers::*;
use super::forms::Form;
use super::links::is_open;
use super::{count_of, edge_row, first_of, holds_members, steps, Answer, Asking, Group, Row, Subject};
use crate::close::may_reach;
use crate::may_run::{calls_of_bases, calls_of_constructors, same_methods, tell_these_bases};
use crate::names::{display_name, ANY};
use crate::ontology::{relation, Bounds, Certainty, Derived, Given, Rule};
use crate::users::is_property;
use anyhow::Result;
use argus_core::{kind, Direction, EdgeRec, EdgeType, NodeLabel, NodeRec};
use std::collections::{BTreeSet, HashMap, HashSet};
use NodeLabel::{ApiEndpoint, File};

/// The links of a symbol or a file from outside itself.
pub(super) struct Uses {
    edges: Vec<EdgeRec>,
    nodes: HashMap<String, NodeRec>,
    of_bases: OfBases,
}

/// What [`calls_of_bases`] gives: each call with the id of the method that it may run.
pub(super) type OfBases = Vec<(String, EdgeRec)>;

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
        // `Cart(items)` names the class and runs its constructor.
        edges.extend(calls_of_constructors(self.store, std::slice::from_ref(&x.node))?);
        edges.sort_by(|a, b| {
            (&a.evidence_file, a.start_line, a.edge_type, &a.from, &a.to).cmp(&(
                &b.evidence_file,
                b.start_line,
                b.edge_type,
                &b.from,
                &b.to,
            ))
        });
        let of_bases = calls_of_bases(self.store, &x.parts)?;
        tell_these_bases(&mut edges, &of_bases);
        let nodes = self.nodes(edges.iter().flat_map(|e| [e.from.clone(), e.to.clone()]))?;
        Ok(Uses { edges, nodes, of_bases })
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

    /// Methods of the same name in types that the one of `x` extends or implements
    /// (`up`), or in types that extend or implement that.
    pub(super) fn same_method(&self, x: &NodeRec, up: bool) -> Result<Vec<NodeRec>> {
        let same = same_methods(self.store, std::slice::from_ref(x), up)?;
        Ok(same.into_values().flatten().collect())
    }

    /// The calls of the same method of a type above, which may run what is asked about, with
    /// their ends. What is in `known` is told already and left out.
    pub(super) fn not_told(
        &self,
        of_bases: OfBases,
        known: &HashSet<String>,
    ) -> Result<(Vec<EdgeRec>, HashMap<String, NodeRec>)> {
        let found = of_bases.into_iter().map(|(_, e)| e);
        let mut calls: Vec<EdgeRec> = found.filter(|e| !known.contains(&e.from)).collect();
        calls.sort_by(|a, b| {
            (&a.evidence_file, a.start_line, &a.from, &a.to).cmp(&(&b.evidence_file, b.start_line, &b.from, &b.to))
        });
        // Two parts of `x` can be what one call may run.
        calls.dedup_by(|a, b| (&a.from, &a.to) == (&b.from, &b.to));
        let nodes = self.nodes(calls.iter().flat_map(|e| [e.from.clone(), e.to.clone()]))?;
        Ok((calls, nodes))
    }

    /// Says which of these calls name an interface that the source does not name for the class.
    pub(super) fn note_fits(
        &mut self,
        x: &Subject,
        (calls, nodes): (&[EdgeRec], &HashMap<String, NodeRec>),
    ) -> Result<()> {
        if calls.is_empty() {
            return Ok(());
        }
        let named = same_methods(self.store, &x.parts, true)?;
        let named: HashSet<&str> = named.values().flatten().map(|m| m.id.as_str()).collect();
        let others = calls.iter().filter(|e| !named.contains(e.to.as_str()));
        let others: Vec<&NodeRec> = others.filter_map(|e| nodes.get(&e.to)).collect();
        if !others.is_empty() {
            let class = if x.node.label == File {
                "A class in it"
            } else {
                "The class"
            };
            self.note(format!(
                "{} Calls in tests are not listed for that.",
                fits(class, &others)
            ));
        }
        Ok(())
    }

    /// [`Asking::not_told`] as a group, and in a sentence.
    pub(super) fn through_bases(
        &mut self,
        x: &Subject,
        of_bases: OfBases,
        known: &HashSet<String>,
    ) -> Result<(Group, String)> {
        let (calls, nodes) = self.not_told(of_bases, known)?;
        self.note_fits(x, (&calls, &nodes))?;
        let rows = self.edge_rows(&calls, &nodes, |e| e.from.clone());
        let runs = if x.is_whole() { "one of its methods" } else { "this one" };
        let sentence = match rows.len() {
            0 => String::new(),
            n => format!(
                " {} the same method of a base type or an interface and may run {runs}.",
                count_of(n, "call is of", "calls are of")
            ),
        };
        let group = self.group(
            &format!("Calls of the same method of a base type or an interface, which may run {runs}"),
            Certainty::Unknown,
            rows.into_iter().map(|(_, r)| r).collect(),
        );
        Ok((group, sentence))
    }
}

/// Which interfaces these are the methods of, for a class that has the same ones and names none.
pub(super) fn fits(class: &str, methods: &[&NodeRec]) -> String {
    let types = methods
        .iter()
        .filter_map(|m| Some(display_name(m).rsplit_once('.')?.0.to_string()));
    let types: BTreeSet<String> = types.map(|name| format!("`{name}`")).collect();
    let types: Vec<String> = types.into_iter().collect();
    let (interfaces, them) = match types.len() {
        1 => ("interface", "it"),
        _ => ("interfaces", "them"),
    };
    let types = first_of(&types, HEADLINE_NAMES);
    format!("{class} fits the {interfaces} {types} by its methods, without naming {them}.")
}

/// What is said of a thing without a known user in place of "the graph knows no caller", where
/// that sounds as if there was none. `may_run` tells of the calls that may run it.
pub(super) fn without_a_user(x: &NodeRec, may_run: &str) -> Option<String> {
    if is_property(x) {
        let name = display_name(x);
        return Some(format!(
            "`{name}` is a property, and the graph does not know who reads it."
        ));
    }
    let is_named_by_none = x.kind == kind::METHOD && !may_run.is_empty();
    is_named_by_none.then(|| format!("No known call names `{}` itself.", display_name(x)))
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
    let title = match x.node.kind.as_str() {
        _ if whole => "Files that import it and code that names it",
        kind::CONSTANT => "Uses it",
        _ => "Names it without calling it",
    };
    groups.extend(a.groups(title, names.clone()));
    groups.extend(a.groups("Through an endpoint or a queue", through.clone()));
    groups.extend(a.groups("In tests", tests.clone()));
    let (group, may_run) = a.through_bases(x, uses.of_bases, &known)?;
    groups.push(group);
    let open = unknown.any() || !may_run.is_empty() || a.stopped;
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
    let only_calls = names.is_empty() && !whole && x.node.kind != kind::CONSTANT;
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
    let total = found.len();
    if let Some(instead) = without_a_user(&x.node, &may_run).filter(|_| total == 0) {
        headline = instead;
    }
    // Both are numbers of things: a test of the name of a production function
    // is not that function.
    let in_tests = told(&tests, &nodes, &x.node).len();
    if in_tests > 0 {
        headline.push_str(&match (in_tests, total) {
            (_, 1) => " It is in a test.".to_string(),
            (t, all) if t == all => " All of them are in tests.".to_string(),
            (t, _) => format!(" {} in tests.", count_of(t, "of them is", "of them are")),
        });
    }
    headline.push_str(&unknown.sentence(total > 0));
    headline.push_str(&a.note_outside_callers(&x.node, open || total > 0)?);
    headline.push_str(&may_run);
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
     `useSWR`, requests and the usual ones of the other languages). In TypeScript, JavaScript and Python the client \
     or a part of the address can stand in another file, and in the first two a function of the project can send the \
     request (`api(\"/orders\")`). Where the front of an address is not written (`process.env.API_URL`), the rest must \
     be the whole path of the endpoint. Other requests are not in the graph.";

/// Who handles an endpoint and who sends requests to it.
pub(super) fn requests(a: &mut Asking, x: &Subject) -> Result<Answer> {
    let edges = a
        .store
        .edges(&x.ids(), &[EdgeType::ExposesApi, EdgeType::CallsApi], Direction::In)?;
    let nodes = a.nodes(edges.iter().flat_map(|e| [e.from.clone(), e.to.clone()]))?;
    let pick = |t: EdgeType, in_test: bool| -> Vec<EdgeRec> {
        edges
            .iter()
            .filter(|e| e.edge_type == t && nodes.get(&e.from).is_some_and(|n| n.is_test) == in_test)
            .cloned()
            .collect()
    };
    let from = |e: &EdgeRec| e.from.clone();
    let handlers = a.edge_rows(&pick(EdgeType::ExposesApi, false), &nodes, from);
    // A server that a test starts for itself is not the one of the program.
    let of_tests = a.edge_rows(&pick(EdgeType::ExposesApi, true), &nodes, from);
    let senders = a.edge_rows(&pick(EdgeType::CallsApi, false), &nodes, from);
    let tests = a.edge_rows(&pick(EdgeType::CallsApi, true), &nodes, from);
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
    let faked = told(&of_tests, &nodes, &x.node);
    if faked.len() > 0 {
        headline.push_str(&match handlers.is_empty() {
            true => {
                let names: Vec<String> = faked.certain.iter().chain(&faked.maybe).cloned().collect();
                let names = first_of(&names, HEADLINE_NAMES);
                format!("{} is handled only in tests, by {names}. ", x.name())
            }
            false => format!(
                "{} in tests. ",
                count_of(faked.len(), "more handler is", "more handlers are")
            ),
        });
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
    groups.extend(a.groups("Handled by, in tests", of_tests));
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
    /// Requests to an address the graph could not match, that may reach one of `endpoints`
    /// by their method and their path.
    pub(super) fn open_requests(&mut self, endpoints: &[&NodeRec]) -> Result<Vec<Row>> {
        if endpoints.is_empty() {
            return Ok(Vec::new());
        }
        let open: Vec<String> = self
            .store
            .nodes_by_label(ApiEndpoint, 100_000)?
            .into_iter()
            .filter(|n| n.kind == kind::UNRESOLVED)
            .filter(|n| {
                let (verb, address) = n.name.split_once(' ').unwrap_or(("", &n.name));
                endpoints.iter().any(|e| {
                    let of = e.name.split_once(' ').map_or("", |(of, _)| of);
                    let agree = verb.is_empty() || verb == ANY || of == ANY || of == verb;
                    agree && may_reach(address, &e.qualified_name)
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
