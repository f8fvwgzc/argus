//! Tables, queues, endpoints and services beside the symbols: how an answer names one, which
//! of them have a name, and how much code uses them.

use crate::may_run::by_id;
use crate::render::first_of;
use crate::schema::bare_graph_name;
use crate::traverse::{resources_named, RESOURCES};
use crate::users::is_for_tests;
use anyhow::Result;
use argus_core::{kind, method, split_words, Direction, EdgeRec, EdgeType, NodeLabel, NodeRec};
use argus_store::GraphStore;
use std::collections::BTreeSet;

/// What can have the name of a symbol, in the order in which it is told. An endpoint has its
/// method and its route in its name, so it never has.
const WITH_A_PLAIN_NAME: [NodeLabel; 3] = [NodeLabel::DbTable, NodeLabel::Queue, NodeLabel::Service];

/// How many schemas are named that have a table of one name.
const PLACES_NAMED: usize = 4;

/// `table orders`, `queue order.created`, `service shop`: how an answer names one, and how it
/// is asked for when something else has its name.
pub fn asked_for(n: &NodeRec) -> String {
    let word = match n.label {
        NodeLabel::DbTable => "table",
        NodeLabel::ApiEndpoint => "endpoint",
        NodeLabel::Service => "service",
        NodeLabel::Repository => "repository",
        NodeLabel::Queue if !n.kind.is_empty() => &n.kind,
        NodeLabel::Queue => "queue",
        NodeLabel::File | NodeLabel::Symbol => return n.name.clone(),
    };
    format!("{word} {}", n.name)
}

/// What a name with its kind in front says: a table and `orders` for `table orders`.
pub fn said(text: &str) -> Option<(NodeLabel, &str)> {
    let (word, name) = text.trim().split_once(' ')?;
    let is_said = |words: &[&str]| words.iter().any(|w| w.eq_ignore_ascii_case(word));
    let (label, _) = RESOURCES.iter().find(|(_, words)| is_said(words))?;
    Some((*label, name.trim()))
}

/// The tables, the queues and the services of this name.
pub fn called(store: &dyn GraphStore, name: &str) -> Result<Vec<NodeRec>> {
    let mut found = Vec::new();
    for label in WITH_A_PLAIN_NAME {
        found.extend(resources_named(store, label, name)?);
    }
    Ok(found)
}

/// The tables, the queues and the services in whose name the words of `text` stand one after
/// the other, without those that are called just so: `units` finds `memory_units`, and so does
/// `memory_unit`. The shortest names first.
pub fn with_words(store: &dyn GraphStore, text: &str) -> Result<Vec<NodeRec>> {
    let wanted = split_words(text);
    let Some((last, before)) = wanted.split_last() else {
        return Ok(Vec::new());
    };
    let is_there = |words: &[String]| match words.split_last() {
        Some((end, rest)) => rest == before && end.starts_with(last.as_str()),
        None => false,
    };
    let mut found = Vec::new();
    for label in WITH_A_PLAIN_NAME {
        let mut nodes = store.nodes_by_label(label, 100_000)?;
        nodes.retain(|n| {
            let is_other = !n.name.eq_ignore_ascii_case(text) && bare_graph_name(&n.name) != Some(text);
            let has_words = || split_words(&n.name).windows(wanted.len()).any(is_there);
            n.kind != kind::UNRESOLVED && is_other && has_words()
        });
        found.extend(nodes);
    }
    found.sort_by(|a, b| (a.name.len(), &a.name, &a.id).cmp(&(b.name.len(), &b.name, &b.id)));
    Ok(found)
}

/// Where one stands: a file and a line, or the folder of a service. Nothing for a table that
/// only code names.
pub fn place(n: &NodeRec) -> String {
    match (n.label, n.file_path.as_str()) {
        (NodeLabel::Service, "") if !matches!(n.qualified_name.as_str(), "" | ".") => {
            format!("  {}/", n.qualified_name)
        }
        (_, "") => String::new(),
        (_, path) => format!("  {path}:{}", n.start_line),
    }
}

/// These, with the tables of one name as one thing. Each schema has its own table `orders`, and
/// which of them a line of code means is often not written: they are asked about together.
pub fn together(things: Vec<NodeRec>) -> Vec<Vec<NodeRec>> {
    let mut out: Vec<Vec<NodeRec>> = Vec::new();
    for n in things {
        match out.iter_mut().find(|same| is_one_table(&same[0], &n)) {
            Some(same) => same.push(n),
            None => out.push(vec![n]),
        }
    }
    // By their places, and last one that only code names.
    let place = |n: &NodeRec| (n.file_path.is_empty(), n.file_path.clone(), n.start_line, n.id.clone());
    out.iter_mut()
        .filter(|same| same.len() > 1)
        .for_each(|same| same.sort_by_cached_key(place));
    out
}

fn is_one_table(a: &NodeRec, b: &NodeRec) -> bool {
    a.label == NodeLabel::DbTable && b.label == a.label && a.name.eq_ignore_ascii_case(&b.name)
}

/// These with one table of each name, for a question that is about all of the name.
pub fn one_table_of_a_name(things: Vec<NodeRec>) -> Vec<NodeRec> {
    let same = together(things).into_iter();
    same.map(|mut same| same.swap_remove(0)).collect()
}

/// The tables of other schemas that have the name of this one.
pub(crate) fn others_of_the_name(store: &dyn GraphStore, table: &NodeRec) -> Result<Vec<NodeRec>> {
    if table.label != NodeLabel::DbTable {
        return Ok(Vec::new());
    }
    let mut same = resources_named(store, table.label, &table.name)?;
    same.retain(|n| n.id != table.id && is_one_table(n, table));
    Ok(together(same).pop().unwrap_or_default())
}

/// In how many schemas a table stands that an answer takes for one, and where. Nothing for a
/// table of one schema, and nothing for what is no table.
pub(crate) fn about_all<'a>(same: impl IntoIterator<Item = &'a NodeRec>) -> Option<String> {
    let is_in_a_schema = |n: &&NodeRec| n.label == NodeLabel::DbTable && !n.file_path.is_empty();
    let tables: Vec<&NodeRec> = same.into_iter().filter(is_in_a_schema).collect();
    let places: Vec<String> = tables.iter().map(|n| place(n).trim().to_string()).collect();
    (places.len() > 1).then(|| {
        format!(
            "{} schemas have a table `{}`: {}. This is about all of them.",
            places.len(),
            tables[0].name,
            first_of(&places, PLACES_NAMED)
        )
    })
}

/// The links of tables of one name, each user once: by its surest link.
pub(crate) fn each_once(links: &mut Vec<(EdgeRec, NodeRec)>) {
    let unsure = |e: &EdgeRec| (e.method != method::STATIC, e.method != method::INFERRED);
    links.sort_by(|(a, m), (b, n)| {
        let thing = (a.edge_type, &m.qualified_name, &m.id).cmp(&(b.edge_type, &n.qualified_name, &n.id));
        let by_link = unsure(a).cmp(&unsure(b)).then(b.confidence.total_cmp(&a.confidence));
        let place = (&a.evidence_file, a.start_line, &a.to).cmp(&(&b.evidence_file, b.start_line, &b.to));
        thing.then(by_link).then(place)
    });
    links.dedup_by(|(b, n), (a, m)| a.edge_type == b.edge_type && m.id == n.id);
}

/// Who uses each of these, in a few words: `written by 2 files, read by 5 files and perhaps 1
/// more`. Tests are told where nothing else is known. Tables that are [`together`] are one.
pub fn used(store: &dyn GraphStore, things: &[&[NodeRec]]) -> Result<Vec<String>> {
    let nodes = || things.iter().copied().flatten();
    let ids: Vec<String> = nodes().map(|n| n.id.clone()).collect();
    let types: Vec<EdgeType> = nodes().flat_map(|n| ways(n.label)).map(|(t, _)| *t).collect();
    let edges = match things.is_empty() {
        true => Vec::new(),
        false => store.edges(&ids, &types, Direction::In)?,
    };
    let from = by_id(store, edges.iter().map(|e| e.from.clone()))?;
    let told = |same: &&[NodeRec]| {
        let label = same.first().map_or(NodeLabel::Symbol, |n| n.label);
        let mut said = Vec::new();
        let mut tests: BTreeSet<&str> = BTreeSet::new();
        for (edge_type, verb) in ways(label) {
            let mut sure: BTreeSet<&str> = BTreeSet::new();
            let mut perhaps: BTreeSet<&str> = BTreeSet::new();
            let is_asked = |e: &&EdgeRec| e.edge_type == *edge_type && same.iter().any(|n| n.id == e.to);
            for e in edges.iter().filter(is_asked) {
                let Some(user) = from.get(&e.from) else { continue };
                // A service is no line of a file.
                let place = match user.label {
                    NodeLabel::Service => user.name.as_str(),
                    _ => e.evidence_file.as_str(),
                };
                let places = match e.method.as_str() {
                    method::STATIC | method::INFERRED if is_for_tests(user) => &mut tests,
                    method::STATIC => &mut sure,
                    method::INFERRED => &mut perhaps,
                    _ => continue,
                };
                places.insert(place);
            }
            perhaps.retain(|place| !sure.contains(place));
            said.extend(way(verb, sure.len(), perhaps.len(), label));
        }
        match (said.is_empty(), tests.len(), label) {
            (false, ..) => said.join(", "),
            (true, 0, NodeLabel::Service) => "the graph knows no service that uses it".to_string(),
            (true, 0, _) => "the graph knows no code that uses it".to_string(),
            (true, n, _) => format!("used by tests in {}", files(n)),
        }
    };
    Ok(things.iter().map(told).collect())
}

/// The links that lead to one from what uses it, and the words for each.
fn ways(label: NodeLabel) -> &'static [(EdgeType, &'static str)] {
    match label {
        NodeLabel::DbTable => &[(EdgeType::WritesTo, "written by"), (EdgeType::ReadsFrom, "read by")],
        NodeLabel::Queue => &[
            (EdgeType::Publishes, "published by"),
            (EdgeType::Consumes, "consumed by"),
        ],
        NodeLabel::ApiEndpoint => &[(EdgeType::ExposesApi, "handled by"), (EdgeType::CallsApi, "called by")],
        NodeLabel::Service => &[(EdgeType::DependsOn, "used by")],
        _ => &[],
    }
}

fn way(verb: &str, sure: usize, perhaps: usize, label: NodeLabel) -> Option<String> {
    let count = |n: usize| match label {
        NodeLabel::Service if n == 1 => "1 service".to_string(),
        NodeLabel::Service => format!("{n} services"),
        _ => files(n),
    };
    match (sure, perhaps) {
        (0, 0) => None,
        (0, n) => Some(format!("perhaps {verb} {}", count(n))),
        (n, 0) => Some(format!("{verb} {}", count(n))),
        (n, more) => Some(format!("{verb} {} and perhaps {more} more", count(n))),
    }
}

fn files(n: usize) -> String {
    match n {
        1 => "1 file".to_string(),
        n => format!("{n} files"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_guess_is_told_apart_from_what_the_source_says() {
        let told = |sure, perhaps| way("read by", sure, perhaps, NodeLabel::DbTable);
        assert_eq!(told(0, 0), None);
        assert_eq!(told(1, 0).as_deref(), Some("read by 1 file"));
        assert_eq!(told(0, 2).as_deref(), Some("perhaps read by 2 files"));
        assert_eq!(told(3, 1).as_deref(), Some("read by 3 files and perhaps 1 more"));
        let service = way("used by", 1, 0, NodeLabel::Service);
        assert_eq!(service.as_deref(), Some("used by 1 service"));
    }

    #[test]
    fn each_is_named_by_what_it_is() {
        let node = |label, name: &str, kind: &str| asked_for(&NodeRec::bare("1", label, name, name, kind));
        assert_eq!(node(NodeLabel::DbTable, "orders", "migrations:db"), "table orders");
        assert_eq!(node(NodeLabel::Queue, "order.created", "topic"), "topic order.created");
        assert_eq!(node(NodeLabel::Queue, "order.created", ""), "queue order.created");
        assert_eq!(
            node(NodeLabel::ApiEndpoint, "GET /orders", "GET"),
            "endpoint GET /orders"
        );
        // The folder of a service can be the whole repository, which has no name.
        let service = NodeRec::bare("1", NodeLabel::Service, "shop", "", "");
        assert_eq!(asked_for(&service), "service shop");
    }
}
