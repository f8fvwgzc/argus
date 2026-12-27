//! Tests that lead to a thing over more steps than a walk goes. That a walk of a few
//! steps met no test does not say that there is none, and a reader takes it for that.

use crate::ontology::{explore, has_message, ways_within, Bounds, Certainty, Derived, Given, Rule};
use crate::traverse::{tests_by_name, used_by_tests, Reached};
use anyhow::Result;
use argus_core::{method, Direction, EdgeRec, EdgeType, NodeRec};
use argus_store::GraphStore;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Calls, requests and messages between a test and the thing at most.
const MOST_STEPS: usize = 8;

/// The tests from which a way leads to a thing.
#[derive(Debug, Default)]
pub(crate) struct FarTests {
    /// The nearest first and then by name. Test code that only serves these is none of them.
    pub tests: Vec<Reached>,
    /// The ids of those whose way leads through a queue.
    pub by_message: HashSet<String>,
    /// What lies between them and the thing, each by its shortest way.
    pub between: Vec<Reached>,
    /// The links from each test to the thing, by the id of the test. `between` does not tell them: what
    /// lies on the way of a test can have a shorter one of its own, through a queue.
    pub ways: HashMap<String, Vec<EdgeRec>>,
    /// Not everything that leads to the thing was looked at.
    pub is_cut: bool,
    /// One of `by_message` can have a way through no queue that is longer than was looked at.
    pub more_by_calls: bool,
    /// Next to `by_message`: code that runs the thing sends a message of its own, to something that does
    /// not lead to the thing. The tests there are linked to the thing too, and are not among these.
    pub is_sent_on: bool,
}

/// The tests that lead to one of the things with these ids.
pub(crate) fn far_tests(store: &dyn GraphStore, ids: &[String]) -> Result<FarTests> {
    let bounds = Bounds {
        steps: MOST_STEPS,
        ..Bounds::of(Rule::FlowsTo, None)
    };
    let to = Given::To;
    let found = ways_within(to, bounds, |bounds| explore(store, Rule::FlowsTo, ids, to, bounds))?;
    let from: Vec<String> = found.facts.iter().map(|f| f.from.clone()).collect();
    let nodes: HashMap<String, NodeRec> = store.nodes(&from)?.into_iter().map(|n| (n.id.clone(), n)).collect();
    let is_test = |id: &str| nodes.get(id).is_some_and(|n| n.is_test);
    let no_tests = no_tests_among(store, found.facts.iter().chain(&found.replaced), &nodes)?;
    let mut out = FarTests {
        is_cut: found.stopped.is_some(),
        more_by_calls: found.stopped_without.is_some(),
        ..FarTests::default()
    };
    let mut between: BTreeMap<&str, Reached> = BTreeMap::new();
    let tests = found.facts.iter().filter(|f| is_test(&f.from));
    for fact in tests.filter(|f| !no_tests.has(&f.from)) {
        if has_message(&fact.premises) {
            out.by_message.insert(fact.from.clone());
        }
        let way = fact.nodes().unwrap_or_default();
        for (at, id) in way.iter().enumerate().take(fact.premises.len()) {
            let Some(node) = nodes.get(*id) else { continue };
            let here = reached(node, &fact.premises[at..], way[at + 1]);
            if at == 0 {
                out.tests.push(here);
                out.ways.insert(fact.from.clone(), fact.premises.clone());
            } else if between.get(id).is_none_or(|known| here.hops < known.hops) {
                // The shortest way of each: so the ways of several tests lead on, and in no circle.
                between.insert(id, here);
            }
        }
    }
    out.tests.sort_by(|a, b| {
        (a.hops, &a.node.qualified_name, &a.node.id).cmp(&(b.hops, &b.node.qualified_name, &b.node.id))
    });
    out.between = between.into_values().collect();
    if !out.by_message.is_empty() {
        let running = found.facts.iter().filter(|f| !has_message(&f.premises));
        let running = running.map(|f| &f.from).filter(|id| !is_test(id));
        let running: Vec<String> = ids.iter().chain(running).cloned().collect();
        let sent = store.edges(&running, &[EdgeType::Publishes], Direction::Out)?;
        let known: HashSet<&String> = ids.iter().chain(&from).collect();
        out.is_sent_on = takers_of(store, &sent)?.iter().any(|id| !known.contains(id));
    }
    Ok(out)
}

/// The ids of what takes the messages that these links send.
fn takers_of<'a>(store: &dyn GraphStore, sent: impl IntoIterator<Item = &'a EdgeRec>) -> Result<BTreeSet<String>> {
    let is_known = |e: &&EdgeRec| e.method != method::UNRESOLVED;
    let queues: BTreeSet<String> = sent.into_iter().filter(is_known).map(|e| e.to.clone()).collect();
    let queues: Vec<String> = queues.into_iter().collect();
    let takes = store.edges(&queues, &[EdgeType::Consumes], Direction::In)?;
    Ok(takes.iter().filter(is_known).map(|e| e.from.clone()).collect())
}

/// The ids of test code that leads to a thing and is not told as a test.
#[derive(Debug)]
pub(crate) struct NoTests {
    /// What only serves other test code.
    pub helpers: HashSet<String>,
    /// What only runs tests that are told themselves: a `main` at the end of the file.
    pub mains: HashSet<String>,
}

impl NoTests {
    pub(crate) fn has(&self, id: &str) -> bool {
        self.helpers.contains(id) || self.mains.contains(id)
    }
}

/// Which test code is no test, by the `ways` that lead to a thing: what a test gets there over, and
/// around a message what serves the tests. A test of pytest is one whoever calls it.
pub(crate) fn no_tests_among<'a>(
    store: &dyn GraphStore,
    ways: impl Iterator<Item = &'a Derived>,
    nodes: &HashMap<String, NodeRec>,
) -> Result<NoTests> {
    let is_test = |id: &str| nodes.get(id).is_some_and(|n| n.is_test);
    let ways: Vec<&Derived> = ways.filter(|f| is_test(&f.from)).collect();
    let passed = ways.iter().flat_map(|f| f.before_a_message());
    let mut helpers: HashSet<String> = passed.filter(|id| is_test(id)).map(str::to_string).collect();
    let mut mains = HashSet::new();
    if ways.iter().any(|f| has_message(&f.premises)) {
        helpers.extend(helpers_at_a_message(store, &ways, nodes)?);
        let named = tests_by_name(store, nodes.values().filter(|n| n.is_test))?;
        let runs_one = |f: &Derived| f.before_a_message().iter().any(|id| *id != f.to && named.contains(*id));
        let running = ways.iter().filter(|f| !named.contains(&f.from) && runs_one(f));
        mains.extend(running.map(|f| f.from.clone()));
        helpers.retain(|id| !named.contains(id) && !mains.contains(id));
    }
    Ok(NoTests { helpers, mains })
}

/// Test code that leads to the thing by one of these `ways` and serves a test that sends a message.
/// The test calls it to send the message, and the way that is known of the test need not lead over
/// that call. Or it takes the message, a fake worker: nobody on a way starts it, so it is a helper
/// when other test code uses it.
fn helpers_at_a_message(
    store: &dyn GraphStore,
    ways: &[&Derived],
    nodes: &HashMap<String, NodeRec>,
) -> Result<HashSet<String>> {
    let from: HashSet<&str> = ways.iter().map(|f| f.from.as_str()).collect();
    let sending: Vec<&&Derived> = ways.iter().filter(|f| has_message(&f.premises)).collect();
    let senders: Vec<String> = sending.iter().map(|f| f.from.clone()).collect();
    let calls = store.edges(&senders, &[EdgeType::Calls], Direction::In)?.into_iter();
    let calls = calls.filter(|e| e.from != e.to && from.contains(e.from.as_str()));
    let mut helpers: HashSet<String> = calls.map(|e| e.to).collect();

    let sent = sending.iter().flat_map(|f| &f.premises);
    let taking = takers_of(store, sent.filter(|e| e.edge_type == EdgeType::Publishes))?;
    let taking = taking.iter().filter(|id| from.contains(id.as_str()));
    let taking: Vec<NodeRec> = taking.filter_map(|id| nodes.get(id)).cloned().collect();
    helpers.extend(used_by_tests(store, &taking)?);
    Ok(helpers)
}

/// A node with the `way` that leads from it to the thing, over `next` first.
fn reached(node: &NodeRec, way: &[EdgeRec], next: &str) -> Reached {
    let how = match Certainty::of_chain(way) {
        Certainty::Certain => method::STATIC,
        _ => method::INFERRED,
    };
    Reached {
        node: node.clone(),
        hops: u8::try_from(way.len()).unwrap_or(u8::MAX),
        confidence: way.iter().map(|e| e.confidence).fold(1.0, f64::min),
        method: how.to_string(),
        via: way[0].clone(),
        parent: next.to_string(),
    }
}
