//! The way between two things that a request writes as code. Who names both
//! asks how the one leads to the other, and neither the users of the one nor
//! what the other calls says it.

use super::{is_type, provenance, resource_line};
use crate::ask::{ask, Answer, AskOptions};
use crate::names::display_name;
use crate::ontology::{explore, relation, Bounds, Derived, Given, Rule};
use crate::render::site;
use crate::seeds::Seed;
use anyhow::Result;
use argus_core::{split_words, NodeLabel, NodeRec};
use argus_store::GraphStore;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::time::Duration;

/// Steps of a way at most: nobody reads a longer one as an answer.
const MOST_STEPS: usize = 7;
/// Nodes looked at for the ways from one name.
const LOOKED_AT: usize = 1000;

/// A section for every two of the names the request writes as code: the surest
/// and then the shortest way from one to the other, whichever leads there. The
/// longest comes first, and one that is a part of another is left out.
pub(super) fn ways(store: &dyn GraphStore, seeds: &[Seed], nodes: &HashMap<String, NodeRec>) -> Result<Vec<String>> {
    let named = named(store, seeds, nodes)?;
    if named.len() < 2 {
        return Ok(Vec::new());
    }
    let bounds = Bounds {
        steps: MOST_STEPS,
        nodes: LOOKED_AT,
        ..Bounds::of(Rule::FlowsTo, None)
    };
    let mut best: BTreeMap<(usize, usize), Derived> = BTreeMap::new();
    for (i, from) in named.iter().enumerate() {
        // A class and its own method are one place.
        let others = named.iter().enumerate().filter(|(_, to)| to.is_disjoint(from));
        let others: Vec<(usize, &BTreeSet<String>)> = others.collect();
        let from: Vec<String> = from.iter().cloned().collect();
        for way in explore(store, Rule::FlowsTo, &from, Given::From, &bounds)?.facts {
            let Some((j, _)) = others.iter().find(|(_, to)| to.contains(&way.to)) else {
                continue;
            };
            let two = (i.min(*j), i.max(*j));
            let worth = |way: &Derived| (way.certainty, way.premises.len());
            if best.get(&two).is_none_or(|known| worth(&way) < worth(known)) {
                best.insert(two, way);
            }
        }
    }
    let mut ways: Vec<Derived> = best.into_values().collect();
    ways.sort_by_key(|way| Reverse(way.premises.len()));
    let is_told = |(i, way): &(usize, &Derived)| {
        let has_all = |longer: &Derived| way.premises.iter().all(|e| longer.premises.contains(e));
        ways[..*i].iter().any(has_all)
    };
    let new = ways.iter().enumerate().filter(|way| !is_told(way));
    new.map(|(_, way)| section(store, way)).collect()
}

/// What `argus ask` says of the way from the one to the other, for a request that asks for a
/// way between two names when [`ways`] has none.
pub(super) fn no_way(
    store: &dyn GraphStore,
    task: &str,
    seeds: &[Seed],
    nodes: &HashMap<String, NodeRec>,
) -> Result<Option<String>> {
    // The likeliest thing of each name, in the order of the request.
    let mut ends: BTreeMap<usize, &NodeRec> = BTreeMap::new();
    for seed in seeds {
        if let Some((name, node)) = seed.name.zip(nodes.get(&seed.hit.id)) {
            ends.entry(name).or_insert(node);
        }
    }
    let ends: Vec<&NodeRec> = ends.into_values().collect();
    let [from, to] = ends[..] else {
        return Ok(None);
    };
    if !asks_for_a_way(task) {
        return Ok(None);
    }
    let question = format!("how does {} reach {}", display_name(from), display_name(to));
    let options = AskOptions {
        target: Some(format!("{},{}", from.id, to.id)),
        // It ends by the number of things it looks at, so that it always says the same.
        time: Duration::from_secs(3600),
        ..AskOptions::default()
    };
    Ok(match ask(store, &question, &options)? {
        Answer::Given(found) if found.candidates.is_empty() => Some(found.headline),
        _ => None,
    })
}

/// `how does a use b`, `does a reach b`, `the way from a to b`.
fn asks_for_a_way(task: &str) -> bool {
    const LEADS: [&str; 10] = [
        "arrive", "come", "comes", "get", "gets", "lead", "leads", "way", "path", "chain",
    ];
    const ASKS: [&str; 6] = ["are", "can", "did", "do", "does", "is"];
    let words = split_words(task);
    let mut pairs = words.iter().zip(words.iter().skip(1));
    words
        .iter()
        .any(|w| matches!(w.as_str(), "reach" | "reaches" | "reached"))
        || pairs.any(|(word, next)| {
            word == "how" && ASKS.contains(&next.as_str())
                || LEADS.contains(&word.as_str()) && ["to", "from", "at", "between"].contains(&next.as_str())
        })
}

/// The starting points of each name that is written as code. The calls of a
/// class are those of its methods, so they stand for it too.
fn named(store: &dyn GraphStore, seeds: &[Seed], nodes: &HashMap<String, NodeRec>) -> Result<Vec<BTreeSet<String>>> {
    let mut named: BTreeMap<usize, BTreeSet<String>> = BTreeMap::new();
    for seed in seeds {
        let Some((name, node)) = seed.name.zip(nodes.get(&seed.hit.id)) else {
            continue;
        };
        let ids = named.entry(name).or_default();
        ids.insert(node.id.clone());
        if is_type(node) {
            let inside = format!("{}.", node.qualified_name);
            let of_file = store.symbols_of_file(&node.file_path)?.into_iter();
            ids.extend(of_file.filter(|n| n.qualified_name.starts_with(&inside)).map(|n| n.id));
        }
    }
    Ok(named.into_values().collect())
}

/// `## From create_order to insert_order`, and a line for each step.
fn section(store: &dyn GraphStore, way: &Derived) -> Result<String> {
    let ids: Vec<String> = way
        .nodes()
        .unwrap_or_default()
        .into_iter()
        .map(str::to_string)
        .collect();
    let nodes: HashMap<String, NodeRec> = store.nodes(&ids)?.into_iter().map(|n| (n.id.clone(), n)).collect();
    let name = |id: &String| match nodes.get(id) {
        Some(n) if n.label == NodeLabel::Symbol => display_name(n),
        Some(n) => resource_line(n),
        None => id.clone(),
    };
    let mut text = format!("\n## From {} to {}\n", name(&way.from), name(&way.to));
    for (e, to) in way.premises.iter().zip(ids.iter().skip(1)) {
        let relation = relation(e.edge_type);
        let does = if e.to == *to { relation.verb } else { relation.inverse };
        let mark = provenance(&e.method, e.confidence);
        text.push_str(&format!("{does} {}{}{mark}\n", name(to), site(e, "")));
    }
    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn who_asks_how_one_leads_to_the_other_asks_for_a_way() {
        for asks in [
            "how does `lend` get to `make_label`",
            "does `lend` ever reach `make_label`?",
            "show me the way from `lend` to `make_label`",
        ] {
            assert!(asks_for_a_way(asks), "{asks}");
        }
        for does_not in ["rename `lend` to `borrow`", "`lend` must log what `make_label` says"] {
            assert!(!asks_for_a_way(does_not), "{does_not}");
        }
    }
}
