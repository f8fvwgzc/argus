//! The vocabulary of the code graph as data, and the rules that derive facts
//! from it.
//!
//! [`RELATIONS`] names every edge type: what it may start and end at, and the
//! verb for either direction. [`RULES`] says which edges a derived relation
//! follows: a test *covers* a symbol, a service *depends on* another, an
//! endpoint *reaches* a table, a change *affects* what depends on it, one
//! place of the code *flows to* another.
//!
//! A derived fact ([`Derived`]) carries its premises: the stored edges, in
//! order, that lead from one end to the other. It is worked out when it is
//! asked for and never stored. It is *certain* only when every premise was read
//! from the source (`static`); one premise matched by name alone makes it a
//! *maybe*. So does a table in the middle of a chain when it is not sure that
//! the code on its two sides means the same one ([`Tables`]). An edge without a
//! known target proves nothing, so it is never a premise:
//! [`Explored::unresolved`] hands those out apart.
//!
//! [`check`] takes nothing on trust: it looks up each premise again and refuses
//! a chain that does not connect. (The idea of derived facts that carry their
//! proof comes from the author's onto-intelli.)

use crate::may_run::BY_BASE;
use crate::names::family;
use anyhow::Result;
use argus_core::{kind, method, Direction, EdgeRec, EdgeType, NodeLabel, NodeRec};
use argus_store::GraphStore;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::time::Instant;

// ---------------------------------------------------------------------------
// Relations
// ---------------------------------------------------------------------------

/// One relation of the graph: an edge type, what it connects, and how to say it.
#[derive(Debug, Clone, Copy)]
pub struct Relation {
    pub edge: EdgeType,
    pub domain: &'static [NodeLabel],
    pub range: &'static [NodeLabel],
    /// `from` VERB `to`.
    pub verb: &'static str,
    /// `to` INVERSE `from`.
    pub inverse: &'static str,
}

const fn relation_of(
    edge: EdgeType,
    domain: &'static [NodeLabel],
    range: &'static [NodeLabel],
    verb: &'static str,
    inverse: &'static str,
) -> Relation {
    Relation {
        edge,
        domain,
        range,
        verb,
        inverse,
    }
}

/// Every relation of the graph, in the order of [`EdgeType::ALL`].
pub const RELATIONS: [Relation; 15] = {
    use EdgeType as E;
    use NodeLabel::{ApiEndpoint, DbTable, File, Queue, Repository, Service, Symbol};
    [
        relation_of(
            E::Contains,
            &[Repository, Service, File],
            &[Service, File, Symbol],
            "contains",
            "is in",
        ),
        relation_of(E::Imports, &[File], &[File], "imports", "is imported by"),
        relation_of(E::Calls, &[Symbol], &[Symbol], "calls", "is called by"),
        relation_of(E::Inherits, &[Symbol], &[Symbol], "extends", "is extended by"),
        relation_of(E::Implements, &[Symbol], &[Symbol], "implements", "is implemented by"),
        relation_of(E::References, &[Symbol], &[Symbol], "names", "is named by"),
        relation_of(E::ExposesApi, &[Symbol], &[ApiEndpoint], "handles", "is handled by"),
        relation_of(
            E::CallsApi,
            &[Symbol],
            &[ApiEndpoint],
            "sends a request to",
            "is requested by",
        ),
        relation_of(E::ReadsFrom, &[Symbol], &[DbTable], "reads", "is read by"),
        relation_of(E::WritesTo, &[Symbol], &[DbTable], "writes", "is written by"),
        relation_of(E::Publishes, &[Symbol], &[Queue], "publishes to", "is fed by"),
        relation_of(E::Consumes, &[Symbol], &[Queue], "consumes", "is consumed by"),
        relation_of(E::TestedBy, &[Symbol], &[Symbol], "is tested by", "tests"),
        relation_of(E::DependsOn, &[Service], &[Service], "depends on", "is needed by"),
        relation_of(E::RefersTo, &[DbTable], &[DbTable], "refers to", "is referred to by"),
    ]
};

/// The relation of an edge type. The table has one for each, in the order of
/// the enum (a test holds it to that).
pub fn relation(edge: EdgeType) -> &'static Relation {
    &RELATIONS[edge as usize]
}

// ---------------------------------------------------------------------------
// Rules
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Rule {
    Covers,
    DependsOn,
    Reaches,
    Affects,
    FlowsTo,
}

/// What a derived relation follows. A chain goes from the fact's `from` to its
/// `to`; each premise is one stored edge, passed the way it points (`along`) or
/// the other way round (`against`).
#[derive(Debug, Clone, Copy)]
pub struct RuleDef {
    pub rule: Rule,
    /// `from` NAME `to`.
    pub name: &'static str,
    /// The rule in one sentence, for a document or an answer.
    pub says: &'static str,
    pub domain: &'static [NodeLabel],
    pub range: &'static [NodeLabel],
    pub along: &'static [EdgeType],
    pub against: &'static [EdgeType],
    /// Passed the other way round as the first premise only.
    pub first_against: &'static [EdgeType],
    pub most_steps: usize,
}

/// The rules, in the order of [`Rule`].
pub const RULES: [RuleDef; 5] = {
    use EdgeType as E;
    use NodeLabel::{ApiEndpoint, DbTable, File, Queue, Service, Symbol};
    const ANY: &[NodeLabel] = &[Symbol, File, Service, ApiEndpoint, DbTable, Queue];
    [
        RuleDef {
            rule: Rule::Covers,
            name: "covers",
            says: "A test covers a symbol when it calls it, directly or through other calls.",
            domain: &[Symbol],
            range: &[Symbol],
            along: &[E::Calls],
            against: &[],
            first_against: &[],
            most_steps: 6,
        },
        RuleDef {
            rule: Rule::DependsOn,
            name: "depends on",
            says: "A service depends on another when its code uses it, directly or through other services.",
            domain: &[Service],
            range: &[Service],
            along: &[E::DependsOn],
            against: &[],
            first_against: &[],
            most_steps: 6,
        },
        RuleDef {
            rule: Rule::Reaches,
            name: "reaches",
            says: "An endpoint reaches a table when its handler reads or writes it, calls something that does, or sends a request to an endpoint that does.",
            domain: &[ApiEndpoint, Symbol],
            range: &[DbTable],
            along: &[E::Calls, E::CallsApi, E::ReadsFrom, E::WritesTo],
            against: &[E::ExposesApi],
            first_against: &[],
            most_steps: 8,
        },
        RuleDef {
            rule: Rule::Affects,
            name: "affects",
            says: "A change affects what depends on the changed thing, step by step; a change of a table affects the code that reads it and the code that writes it.",
            domain: ANY,
            range: ANY,
            along: &[E::ExposesApi, E::WritesTo, E::Publishes],
            against: &[
                E::Imports,
                E::Calls,
                E::Inherits,
                E::Implements,
                E::References,
                E::CallsApi,
                E::ReadsFrom,
                E::Consumes,
                E::DependsOn,
            ],
            first_against: &[E::WritesTo, E::Publishes],
            most_steps: 6,
        },
        RuleDef {
            rule: Rule::FlowsTo,
            name: "flows to",
            says: "One place of the code leads to another along calls, requests to an endpoint and messages on a queue.",
            domain: &[Symbol, ApiEndpoint, Queue],
            range: &[Symbol, ApiEndpoint, Queue, DbTable],
            along: &[E::Calls, E::CallsApi, E::Publishes, E::ReadsFrom, E::WritesTo],
            against: &[E::ExposesApi, E::Consumes],
            first_against: &[],
            most_steps: 12,
        },
    ]
};

impl Rule {
    pub fn def(self) -> &'static RuleDef {
        &RULES[self as usize]
    }
}

// ---------------------------------------------------------------------------
// Derived facts
// ---------------------------------------------------------------------------

/// How far an answer can be relied on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Certainty {
    /// Every premise was read from the source.
    Certain,
    /// At least one premise is a guess (a name, the path of a request, a route
    /// that was not all read), or two premises meet at a table that is known by
    /// its name alone.
    Maybe,
    /// The graph does not know the target, or does not have the edge.
    Unknown,
}

impl Certainty {
    /// What one stored edge is worth.
    pub fn of(edge: &EdgeRec) -> Certainty {
        match edge.method.as_str() {
            method::STATIC => Certainty::Certain,
            method::INFERRED | BY_BASE => Certainty::Maybe,
            _ => Certainty::Unknown,
        }
    }

    /// A chain is worth what its weakest premise is.
    pub fn of_chain(premises: &[EdgeRec]) -> Certainty {
        premises.iter().map(Certainty::of).max().unwrap_or(Certainty::Certain)
    }

    pub fn word(self) -> &'static str {
        match self {
            Certainty::Certain => "certain",
            Certainty::Maybe => "maybe",
            Certainty::Unknown => "unknown",
        }
    }
}

/// A fact that follows from stored edges, with the edges it follows from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Derived {
    pub rule: Rule,
    pub from: String,
    pub to: String,
    /// The edges that lead from `from` to `to`, in that order.
    pub premises: Vec<EdgeRec>,
    /// Places in `premises` of what reads a table that the premise before it
    /// writes, where nothing but the name says that it is the same table.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub by_name: Vec<usize>,
    pub certainty: Certainty,
}

impl Derived {
    /// What premise `i` is worth where it stands in the chain.
    pub fn certainty_at(&self, i: usize) -> Certainty {
        let alone = self.premises.get(i).map_or(Certainty::Unknown, Certainty::of);
        if self.by_name.contains(&i) {
            alone.max(Certainty::Maybe)
        } else {
            alone
        }
    }

    /// What the whole chain is worth: what its weakest place is.
    fn worth(&self) -> Certainty {
        let met = if self.by_name.is_empty() {
            Certainty::Certain
        } else {
            Certainty::Maybe
        };
        met.max(Certainty::of_chain(&self.premises))
    }

    /// The nodes of the chain, both ends included; `None` when the premises do
    /// not connect under the rule.
    pub fn nodes(&self) -> Option<Vec<&str>> {
        let def = self.rule.def();
        let mut at = self.from.as_str();
        let mut nodes = vec![at];
        for (i, p) in self.premises.iter().enumerate() {
            let along = def.along.contains(&p.edge_type) && p.from == at;
            let against = (def.against.contains(&p.edge_type) || (i == 0 && def.first_against.contains(&p.edge_type)))
                && p.to == at;
            at = match (along, against) {
                (true, _) => &p.to,
                (false, true) => &p.from,
                (false, false) => return None,
            };
            nodes.push(at);
        }
        (at == self.to).then_some(nodes)
    }

    /// The nodes behind the first one, up to the first queue. What takes a message from there was
    /// started by something else.
    pub(crate) fn before_a_message(&self) -> Vec<&str> {
        let steps = self.premises.iter().take_while(|e| e.edge_type != EdgeType::Consumes);
        let nodes = self.nodes().unwrap_or_default().into_iter();
        nodes.take(steps.count() + 1).skip(1).collect()
    }
}

/// Whether the way leads through a queue. What sends a message and what takes it are often two
/// programs, and a test runs one of them: that each link is certain does not say that the test runs
/// what is at the other end.
pub(crate) fn has_message<'a>(way: impl IntoIterator<Item = &'a EdgeRec>) -> bool {
    let types: Vec<EdgeType> = way.into_iter().map(|e| e.edge_type).collect();
    types.contains(&EdgeType::Publishes) && types.contains(&EdgeType::Consumes)
}

/// What a rule derives, each by a way that leads through no queue where there is one: that says more,
/// also when it is longer or a guess.
#[derive(Debug, Default)]
pub(crate) struct Ways {
    pub facts: Vec<Derived>,
    /// The ways through a queue in whose place another one is among the `facts`.
    pub replaced: Vec<Derived>,
    pub stopped: Option<Stopped>,
    /// Why there can be more ways that lead through no queue.
    pub stopped_without: Option<Stopped>,
}

/// The [`Ways`] that `derive` finds within `bounds`.
pub(crate) fn ways_within(
    given: Given,
    bounds: Bounds,
    mut derive: impl FnMut(&Bounds) -> Result<Explored>,
) -> Result<Ways> {
    let found = derive(&bounds)?;
    let mut ways = Ways {
        facts: found.facts,
        stopped: found.stopped,
        ..Ways::default()
    };
    if ways.facts.iter().any(|f| has_message(&f.premises)) {
        let without = Some(EdgeType::Consumes);
        let found = derive(&Bounds { without, ..bounds })?;
        ways.stopped_without = found.stopped;
        let far_end = |f: &Derived| match given {
            Given::From => f.to.clone(),
            Given::To => f.from.clone(),
        };
        let others = found.facts.into_iter().map(|f| (far_end(&f), f));
        let mut others: HashMap<String, Derived> = others.collect();
        for fact in ways.facts.iter_mut().filter(|f| has_message(&f.premises)) {
            if let Some(other) = others.remove(&far_end(fact)) {
                ways.replaced.push(std::mem::replace(fact, other));
            }
        }
    }
    Ok(ways)
}

/// Look up every premise of a derived fact again. `Err` (in plain words) when
/// the chain does not connect, is longer than its rule allows, says more than
/// its premises do, or rests on an edge the graph does not have.
pub fn check(fact: &Derived, store: &dyn GraphStore) -> Result<std::result::Result<(), String>> {
    let mut all = check_all(std::slice::from_ref(fact), store)?;
    Ok(all.pop().unwrap_or(Ok(())))
}

/// [`check`] for many facts with one read of the graph.
pub fn check_all(facts: &[Derived], store: &dyn GraphStore) -> Result<Vec<std::result::Result<(), String>>> {
    let mut from: BTreeSet<String> = BTreeSet::new();
    let mut types: BTreeSet<EdgeType> = BTreeSet::new();
    for p in facts.iter().flat_map(|f| &f.premises) {
        from.insert(p.from.clone());
        types.insert(p.edge_type);
    }
    let from: Vec<String> = from.into_iter().collect();
    let types: Vec<EdgeType> = types.into_iter().collect();
    let mut tables = Tables::new(store);
    let passing = facts.iter().flat_map(|f| f.meetings().map(|i| &f.premises[i - 1..=i]));
    tables.learn(passing.flatten().map(|p| p.from.clone()))?;
    let stored: HashMap<(String, String, EdgeType), EdgeRec> = if from.is_empty() {
        HashMap::new()
    } else {
        store
            .edges(&from, &types, Direction::Out)?
            .into_iter()
            .map(|e| ((e.from.clone(), e.to.clone(), e.edge_type), e))
            .collect()
    };
    let mut verdicts = Vec::new();
    for f in facts {
        let mut by_name = Vec::new();
        for i in f.meetings() {
            if !tables.same(&f.premises[i - 1].from, &f.premises[i].from)? {
                by_name.push(i);
            }
        }
        let verdict = || {
            let def = f.rule.def();
            if f.premises.is_empty() {
                return Err("it has no premise".to_string());
            }
            if f.premises.len() > def.most_steps {
                return Err(format!(
                    "{} steps are more than `{}` follows",
                    f.premises.len(),
                    def.name
                ));
            }
            if f.nodes().is_none() {
                return Err(format!(
                    "its premises do not lead from one end to the other by `{}`",
                    def.name
                ));
            }
            for p in &f.premises {
                let key = (p.from.clone(), p.to.clone(), p.edge_type);
                if stored.get(&key) != Some(p) {
                    return Err(format!(
                        "the graph has no such edge any more: {} at {}:{}",
                        relation(p.edge_type).verb,
                        p.evidence_file,
                        p.start_line
                    ));
                }
            }
            if f.by_name != by_name {
                return Err("it does not say where two pieces of code meet at the name of a table only".to_string());
            }
            if f.certainty != f.worth() || f.certainty == Certainty::Unknown {
                return Err("it is called surer than its weakest premise".to_string());
            }
            Ok(())
        };
        verdicts.push(verdict());
    }
    Ok(verdicts)
}

impl Derived {
    /// Places in the chain where a table is read that the premise before writes.
    fn meetings(&self) -> impl Iterator<Item = usize> + '_ {
        (1..self.premises.len()).filter(|i| {
            let (write, read) = (&self.premises[i - 1], &self.premises[*i]);
            (write.edge_type, read.edge_type) == (EdgeType::WritesTo, EdgeType::ReadsFrom) && write.to == read.to
        })
    }
}

// ---------------------------------------------------------------------------
// Is it the same table?
// ---------------------------------------------------------------------------

/// Where a piece of code stands that writes or reads a table.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Side {
    service: String,
    /// Languages that share their code ([`family`]).
    family: &'static str,
    is_test: bool,
}

/// Tells whether two pieces of code that name a table mean the same one.
pub(crate) struct Tables<'a> {
    store: &'a dyn GraphStore,
    sides: HashMap<String, Side>,
    /// The service of every file, read when it is first needed.
    files: Option<HashMap<String, String>>,
    /// Two services, and whether one surely imports a file of the other.
    linked: HashMap<(String, String), bool>,
}

impl<'a> Tables<'a> {
    pub(crate) fn new(store: &'a dyn GraphStore) -> Self {
        Tables {
            store,
            sides: HashMap::new(),
            files: None,
            linked: HashMap::new(),
        }
    }

    /// Read where these symbols stand.
    pub(crate) fn learn(&mut self, ids: impl Iterator<Item = String>) -> Result<()> {
        let ids: BTreeSet<String> = ids.collect();
        let ids: Vec<String> = ids.into_iter().collect();
        if !ids.is_empty() {
            let side = |n: NodeRec| Side {
                family: family(&n.file_path),
                service: n.service,
                is_test: n.is_test,
            };
            self.sides
                .extend(self.store.nodes(&ids)?.into_iter().map(|n| (n.id.clone(), side(n))));
        }
        Ok(())
    }

    fn side(&self, id: &str) -> Side {
        self.sides.get(id).cloned().unwrap_or_default()
    }

    /// True when the table `writer` writes is surely the one of that name that
    /// `reader` reads.
    pub(crate) fn same(&mut self, writer: &str, reader: &str) -> Result<bool> {
        self.same_for(&self.side(writer), &self.side(reader))
    }

    /// The graph knows a table by its name only. Code of one service in one
    /// language is taken to mean one table by one name, and so is code of two
    /// services when one imports the other. Anything else may be two tables:
    /// two services or two languages can each have a database of their own, and
    /// a test fills tables that production code never sees. Once the graph says
    /// which database a table is in, this is the one place that has to ask it.
    fn same_for(&mut self, writer: &Side, reader: &Side) -> Result<bool> {
        if writer.family != reader.family || (writer.is_test && !reader.is_test) {
            return Ok(false);
        }
        Ok(writer.service == reader.service || self.imports_between(&writer.service, &reader.service)?)
    }

    fn imports_between(&mut self, a: &str, b: &str) -> Result<bool> {
        let key = (a.min(b).to_string(), a.max(b).to_string());
        if let Some(known) = self.linked.get(&key) {
            return Ok(*known);
        }
        let files = match self.files.take() {
            Some(files) => files,
            None => {
                let files = self.store.nodes_by_label(NodeLabel::File, 100_000)?;
                files.into_iter().map(|n| (n.id, n.service)).collect()
            }
        };
        let mut ids: Vec<String> = files
            .iter()
            .filter(|(_, s)| *s == a || *s == b)
            .map(|(id, _)| id.clone())
            .collect();
        ids.sort();
        let linked = self
            .store
            .edges(&ids, &[EdgeType::Imports], Direction::Out)?
            .iter()
            .any(|e| {
                // Of these two, and not of a third one that both import.
                let ends = [&e.from, &e.to].map(|id| files.get(id).map(String::as_str));
                e.method == method::STATIC && (ends == [Some(a), Some(b)] || ends == [Some(b), Some(a)])
            });
        self.files = Some(files);
        self.linked.insert(key, linked);
        Ok(linked)
    }
}

// ---------------------------------------------------------------------------
// Deriving
// ---------------------------------------------------------------------------

/// The end of a fact that is given.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Given {
    /// The start nodes are the facts' `from`: everything they lead to is derived.
    From,
    /// The start nodes are the facts' `to`: everything that leads to them is derived.
    To,
}

/// How far a derivation goes.
#[derive(Debug, Clone, Copy)]
pub struct Bounds {
    pub steps: usize,
    pub nodes: usize,
    pub until: Option<Instant>,
    /// An edge type that is left out: only the code that writes a table, or no message.
    pub without: Option<EdgeType>,
}

impl Bounds {
    pub fn of(rule: Rule, until: Option<Instant>) -> Bounds {
        Bounds {
            steps: rule.def().most_steps,
            nodes: 3000,
            until,
            without: None,
        }
    }
}

/// Why a derivation ended before it had seen everything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stopped {
    Time,
    Nodes,
    /// Nodes at the last step have neighbours that were not followed.
    Steps,
}

#[derive(Debug, Clone, Default)]
pub struct Explored {
    /// One fact per node that was reached, nearest first: by a certain chain
    /// when there is one, else by the shortest chain with a guess in it.
    pub facts: Vec<Derived>,
    /// Edges without a known target that leave a node on the way (the start
    /// nodes included). They prove nothing and are not followed.
    pub unresolved: Vec<EdgeRec>,
    pub stopped: Option<Stopped>,
}

impl Default for Derived {
    fn default() -> Self {
        Derived {
            rule: Rule::Affects,
            from: String::new(),
            to: String::new(),
            premises: Vec::new(),
            by_name: Vec::new(),
            certainty: Certainty::Unknown,
        }
    }
}

/// One way on from a node.
#[derive(Debug, Clone)]
struct Way {
    next: String,
    edge: EdgeRec,
    /// Only the name of the table between says that this follows from the edge before.
    by_name: bool,
}

impl Way {
    fn certainty(&self) -> Certainty {
        let alone = Certainty::of(&self.edge);
        if self.by_name {
            alone.max(Certainty::Maybe)
        } else {
            alone
        }
    }
}

/// The surer way first, then a fixed order, so that of several chains of the
/// same length the same one is always shown.
fn surest_first(a: &Way, b: &Way) -> std::cmp::Ordering {
    let (x, y) = (&a.edge, &b.edge);
    a.certainty()
        .cmp(&b.certainty())
        .then(y.confidence.total_cmp(&x.confidence))
        .then((x.edge_type, &x.evidence_file, x.start_line).cmp(&(y.edge_type, &y.evidence_file, y.start_line)))
        .then((&x.from, &x.to).cmp(&(&y.from, &y.to)))
}

/// Stands between the id of a table and the number of the side that led to it.
const SIDE: char = '\u{1}';

/// The node a place in the search stands for.
fn node_of(place: &str) -> &str {
    place.split(SIDE).next().unwrap_or(place)
}

/// Gives every table that is passed a place of its own in `ways` for each side
/// of the code that leads to it. One table can be written by two services and
/// read by both: what each reads surely is what its own side wrote, and a
/// search that keeps one way to the table would know only one of the two.
fn part_tables(
    store: &dyn GraphStore,
    given: Given,
    starts: &BTreeSet<String>,
    ways: &mut HashMap<String, Vec<Way>>,
) -> Result<()> {
    let (into, on) = match given {
        Given::From => (EdgeType::WritesTo, EdgeType::ReadsFrom),
        Given::To => (EdgeType::ReadsFrom, EdgeType::WritesTo),
    };
    // table -> who leads to it
    let mut passed: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (here, list) in ways.iter() {
        for w in list
            .iter()
            .filter(|w| w.edge.edge_type == into && !starts.contains(&w.next))
        {
            if ways
                .get(&w.next)
                .is_some_and(|l| l.iter().any(|o| o.edge.edge_type == on))
            {
                passed.entry(w.next.clone()).or_default().insert(here.clone());
            }
        }
    }
    if passed.is_empty() {
        return Ok(());
    }
    let mut tables = Tables::new(store);
    let beyond = passed
        .keys()
        .filter_map(|t| ways.get(t))
        .flatten()
        .map(|w| w.next.clone());
    tables.learn(passed.values().flatten().cloned().chain(beyond))?;
    for (table, by) in passed {
        let onward = ways.remove(&table).unwrap_or_default();
        let sides: BTreeSet<Side> = by.iter().map(|here| tables.side(here)).collect();
        for (i, side) in sides.iter().enumerate() {
            let place = format!("{table}{SIDE}{i}");
            for here in by.iter().filter(|here| tables.side(here) == *side) {
                for w in ways.get_mut(here).into_iter().flatten() {
                    if w.next == table && w.edge.edge_type == into {
                        w.next.clone_from(&place);
                    }
                }
            }
            let mut list = onward.clone();
            for w in list.iter_mut().filter(|w| w.edge.edge_type == on) {
                let far = tables.side(&w.next);
                w.by_name = !match given {
                    Given::From => tables.same_for(side, &far)?,
                    Given::To => tables.same_for(&far, side)?,
                };
            }
            ways.insert(place, list);
        }
    }
    Ok(())
}

/// Everything `rule` derives from the `starts`, with its chain.
///
/// The edges around the starts are read level by level, then searched twice in
/// memory: over what is certain alone, then over all resolved edges for the
/// rest. A fact is therefore certain whenever any certain chain of
/// the allowed length exists, also when a shorter one holds a guess.
pub fn explore(
    store: &dyn GraphStore,
    rule: Rule,
    starts: &[String],
    given: Given,
    bounds: &Bounds,
) -> Result<Explored> {
    let def = rule.def();
    // Seen from the other end, what was passed along is passed against.
    let kept = |types: &[EdgeType]| -> Vec<EdgeType> {
        types.iter().copied().filter(|t| Some(*t) != bounds.without).collect()
    };
    let (out_types, in_types) = match given {
        Given::From => (kept(def.along), kept(def.against)),
        Given::To => (kept(def.against), kept(def.along)),
    };
    let mut out = Explored::default();
    let first: BTreeSet<String> = starts.iter().cloned().collect();
    let mut seen: HashSet<String> = first.iter().cloned().collect();
    let mut ways: HashMap<String, Vec<Way>> = HashMap::new();
    let mut frontier: Vec<String> = first.iter().cloned().collect();
    for step in 0..=bounds.steps {
        if frontier.is_empty() {
            break;
        }
        if bounds.until.is_some_and(|t| Instant::now() >= t) {
            out.stopped = Some(Stopped::Time);
            break;
        }
        let mut found: Vec<(String, String, EdgeRec)> = Vec::new(); // (here, next, edge)
        if !out_types.is_empty() {
            for e in store.edges(&frontier, &out_types, Direction::Out)? {
                found.push((e.from.clone(), e.to.clone(), e));
            }
        }
        if !in_types.is_empty() {
            for e in store.edges(&frontier, &in_types, Direction::In)? {
                found.push((e.to.clone(), e.from.clone(), e));
            }
        }
        // What only the first premise may do. (No rule needs it seen from the other end.)
        if step == 0 && given == Given::From && !def.first_against.is_empty() {
            for e in store.edges(&frontier, def.first_against, Direction::In)? {
                found.push((e.to.clone(), e.from.clone(), e));
            }
        }
        // The last round only looks whether anything was left to follow.
        if step == bounds.steps {
            if found
                .iter()
                .any(|(_, next, e)| e.method != method::UNRESOLVED && !seen.contains(next))
            {
                out.stopped = Some(Stopped::Steps);
            }
            break;
        }
        let mut next_frontier: BTreeSet<String> = BTreeSet::new();
        for (here, next, e) in found {
            if e.method == method::UNRESOLVED {
                out.unresolved.push(e);
                continue;
            }
            if !seen.contains(&next) {
                next_frontier.insert(next.clone());
            }
            ways.entry(here).or_default().push(Way {
                next,
                edge: e,
                by_name: false,
            });
        }
        // Cut by id, not by the order the database gave.
        let room = bounds.nodes.saturating_sub(seen.len());
        if next_frontier.len() > room {
            out.stopped = Some(Stopped::Nodes);
        }
        frontier = next_frontier.into_iter().take(room).collect();
        seen.extend(frontier.iter().cloned());
    }
    part_tables(store, given, &first, &mut ways)?;
    for list in ways.values_mut() {
        list.sort_by(|a, b| surest_first(a, b).then(a.next.cmp(&b.next)));
    }
    out.unresolved.sort_by(|a, b| {
        (&a.evidence_file, a.start_line, &a.to, &a.from).cmp(&(&b.evidence_file, b.start_line, &b.to, &b.from))
    });
    out.unresolved.dedup();

    let certain = search(&first, &seen, &ways, bounds.steps, true);
    let any = search(&first, &seen, &ways, bounds.steps, false);
    // Of the places a table has, the surest and then the nearest one.
    // A certain chain can be longer than what `any` found, never missing from it.
    let mut best: BTreeMap<&str, (bool, usize, &String)> = BTreeMap::new();
    for (place, reach) in &any {
        let sure = certain.get(place);
        let this = (sure.is_none(), sure.unwrap_or(reach).steps, place);
        let seen = best.entry(node_of(place)).or_insert(this);
        *seen = this.min(*seen);
    }
    let mut reached: Vec<(usize, &str, &BTreeMap<String, Reach>, &String)> = best
        .into_iter()
        .map(|(node, (guess, steps, place))| (steps, node, if guess { &any } else { &certain }, place))
        .collect();
    reached.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    for (steps, node, tree, place) in reached {
        let mut premises: Vec<EdgeRec> = Vec::new();
        let mut by_name: Vec<usize> = Vec::new();
        let mut at = place.as_str();
        while let Some(r) = tree.get(at) {
            // Read back from the far end: in order for a given `to`, reversed for a given `from`.
            // There the way from the table is the read, here it is the write before it.
            if r.way.by_name {
                by_name.push(match given {
                    Given::From => steps - 1 - premises.len(),
                    Given::To => premises.len() + 1,
                });
            }
            premises.push(r.way.edge.clone());
            at = &r.parent;
        }
        let (from, to) = match given {
            Given::From => {
                premises.reverse();
                by_name.reverse();
                (at.to_string(), node.to_string())
            }
            Given::To => (node.to_string(), at.to_string()),
        };
        let mut fact = Derived {
            rule,
            from,
            to,
            premises,
            by_name,
            certainty: Certainty::Certain,
        };
        fact.certainty = fact.worth();
        out.facts.push(fact);
    }
    Ok(out)
}

struct Reach {
    parent: String,
    way: Way,
    steps: usize,
}

/// Breadth-first search over edges that are already read. One parent per place:
/// the first found, frontier in order of ids, surest way first.
fn search(
    starts: &BTreeSet<String>,
    known: &HashSet<String>,
    ways: &HashMap<String, Vec<Way>>,
    most_steps: usize,
    certain_only: bool,
) -> BTreeMap<String, Reach> {
    let mut found: BTreeMap<String, Reach> = BTreeMap::new();
    let mut frontier: BTreeSet<String> = starts.clone();
    for steps in 1..=most_steps {
        // The surest way in of this round, then the smallest id.
        let mut round: BTreeMap<String, (&String, &Way)> = BTreeMap::new();
        for here in &frontier {
            for way in ways.get(here).into_iter().flatten() {
                let next = &way.next;
                if (certain_only && way.certainty() != Certainty::Certain)
                    || starts.contains(next)
                    || found.contains_key(next)
                    || !known.contains(node_of(next))
                {
                    continue;
                }
                let better = round
                    .get(next)
                    .is_none_or(|(_, w)| surest_first(way, w) == std::cmp::Ordering::Less);
                if better {
                    round.insert(next.clone(), (here, way));
                }
            }
        }
        if round.is_empty() {
            break;
        }
        let round: Vec<(String, Reach)> = round
            .into_iter()
            .map(|(next, (here, way))| {
                let reach = Reach {
                    parent: here.clone(),
                    way: way.clone(),
                    steps,
                };
                (next, reach)
            })
            .collect();
        frontier = round.iter().map(|(next, _)| next.clone()).collect();
        found.extend(round);
    }
    found
}

/// True for the node that stands for a target the graph does not know.
pub fn is_placeholder(kind_or_id: &str) -> bool {
    kind_or_id == kind::UNRESOLVED || kind_or_id.starts_with("unresolved:")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_edge_type_has_its_relation_and_every_rule_its_place() {
        for (i, t) in EdgeType::ALL.into_iter().enumerate() {
            assert_eq!(RELATIONS[i].edge, t);
            assert_eq!(relation(t).edge, t);
            assert!(!relation(t).verb.is_empty() && !relation(t).inverse.is_empty());
        }
        for (i, def) in RULES.iter().enumerate() {
            assert_eq!(def.rule as usize, i);
            assert_eq!(def.rule.def().name, def.name);
        }
    }

    #[test]
    fn affects_follows_every_dependency_the_way_the_model_says() {
        let def = Rule::Affects.def();
        for t in EdgeType::ALL {
            match t.from_depends_on_to() {
                // TESTED_BY repeats the test's own call, which is followed.
                _ if t == EdgeType::TestedBy => {}
                Some(true) => assert!(def.against.contains(&t), "{t}: a change of `to` affects `from`"),
                Some(false) => assert!(def.along.contains(&t), "{t}: a change of `from` affects `to`"),
                None => assert!(!def.along.contains(&t) && !def.against.contains(&t), "{t}"),
            }
        }
    }

    #[test]
    fn a_chain_is_as_sure_as_its_weakest_premise() {
        let edge = |m: &str| EdgeRec {
            from: "a".into(),
            to: "b".into(),
            edge_type: EdgeType::Calls,
            confidence: 0.9,
            method: m.into(),
            evidence_file: "a.py".into(),
            start_line: 1,
            end_line: 1,
        };
        let (s, i) = (edge(method::STATIC), edge(method::INFERRED));
        assert_eq!(Certainty::of_chain(&[s.clone(), s.clone()]), Certainty::Certain);
        assert_eq!(Certainty::of_chain(&[s.clone(), i]), Certainty::Maybe);
        assert_eq!(Certainty::of_chain(&[s, edge(method::UNRESOLVED)]), Certainty::Unknown);
        assert_eq!(serde_json::to_string(&Certainty::Maybe).unwrap(), "\"maybe\"");
    }
}
