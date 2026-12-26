//! Tests that lead to a thing over more steps than a walk goes. That a walk of a few
//! steps met no test does not say that there is none, and a reader takes it for that.

use crate::ontology::{explore, Bounds, Certainty, Derived, Given, Rule};
use crate::traverse::Reached;
use anyhow::Result;
use argus_core::{method, EdgeRec, NodeRec};
use argus_store::GraphStore;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Calls, requests and messages between a test and the thing at most.
const MOST_STEPS: usize = 8;

/// The tests from which a way leads to a thing.
#[derive(Debug, Default)]
pub(crate) struct FarTests {
    /// The nearest first and then by name. Test code that only serves these is none of them.
    pub tests: Vec<Reached>,
    /// What lies between them and the thing.
    pub between: Vec<Reached>,
    /// Not everything that leads to the thing was looked at.
    pub is_cut: bool,
}

/// The tests that lead to one of the things with these ids.
pub(crate) fn far_tests(store: &dyn GraphStore, ids: &[String]) -> Result<FarTests> {
    let bounds = Bounds {
        steps: MOST_STEPS,
        ..Bounds::of(Rule::FlowsTo, None)
    };
    let found = explore(store, Rule::FlowsTo, ids, Given::To, &bounds)?;
    let from: Vec<String> = found.facts.iter().map(|f| f.from.clone()).collect();
    let nodes: HashMap<String, NodeRec> = store.nodes(&from)?.into_iter().map(|n| (n.id.clone(), n)).collect();
    let is_test = |id: &str| nodes.get(id).is_some_and(|n| n.is_test);
    let of_tests: Vec<&Derived> = found.facts.iter().filter(|f| is_test(&f.from)).collect();
    let ways = of_tests.iter().map(|f| f.nodes().unwrap_or_default());
    let helpers: HashSet<&str> = ways
        .flat_map(|way| way.into_iter().skip(1))
        .filter(|id| is_test(id))
        .collect();
    let mut out = FarTests {
        is_cut: found.stopped.is_some(),
        ..FarTests::default()
    };
    let mut between: BTreeMap<&str, Reached> = BTreeMap::new();
    for fact in of_tests.into_iter().filter(|f| !helpers.contains(f.from.as_str())) {
        let way = fact.nodes().unwrap_or_default();
        for (at, id) in way.iter().enumerate().take(fact.premises.len()) {
            let Some(node) = nodes.get(*id) else { continue };
            let here = reached(node, &fact.premises[at..], way[at + 1]);
            if at == 0 {
                out.tests.push(here);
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
    Ok(out)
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
