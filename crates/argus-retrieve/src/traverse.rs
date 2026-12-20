//! Bounded traversals over the stored graph: change impact, execution flow,
//! one-hop dependencies, and turning a name into nodes.

use crate::ontology::Tables;
use anyhow::Result;
use argus_core::{kind, method, unresolved_id, Direction, EdgeRec, EdgeType, NodeLabel, NodeRec};
use argus_store::GraphStore;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Edge types where the `from` node depends on the `to` node, among the edges
/// that connect symbols and the things they touch. File- and service-level
/// edges (IMPORTS, DEPENDS_ON) and CONTAINS are not walked from symbols.
const FROM_DEPENDS: [EdgeType; 7] = [
    EdgeType::Calls,
    EdgeType::Inherits,
    EdgeType::Implements,
    EdgeType::References,
    EdgeType::CallsApi,
    EdgeType::ReadsFrom,
    EdgeType::Consumes,
];
/// Edge types where the `to` node depends on the `from` node.
const TO_DEPENDS: [EdgeType; 4] = [
    EdgeType::ExposesApi,
    EdgeType::WritesTo,
    EdgeType::Publishes,
    EdgeType::TestedBy,
];

/// Execution flows along these from `from` to `to`. It ends at a table:
/// nothing runs because a row was written...
const FLOW_FORWARD: [EdgeType; 5] = [
    EdgeType::Calls,
    EdgeType::CallsApi,
    EdgeType::Publishes,
    EdgeType::ReadsFrom,
    EdgeType::WritesTo,
];
/// ...and along these from `to` to `from` (an endpoint runs its handler, a
/// queue feeds its consumer).
const FLOW_BACKWARD: [EdgeType; 2] = [EdgeType::ExposesApi, EdgeType::Consumes];

#[derive(Debug, Clone)]
pub struct WalkOptions {
    pub depth: u8,
    pub max_nodes: usize,
    /// A node that was not a start node and has at least this many neighbours
    /// is reported but not expanded: everything is near a hub.
    pub hub_degree: i64,
}

impl Default for WalkOptions {
    fn default() -> Self {
        WalkOptions {
            depth: 3,
            max_nodes: 200,
            hub_degree: 50,
        }
    }
}

/// A node found by a walk, with how sure the path to it is.
#[derive(Debug, Clone, Serialize)]
pub struct Reached {
    pub node: NodeRec,
    pub hops: u8,
    /// Lowest confidence on the first path that reached it.
    pub confidence: f64,
    /// Weakest method on that path: a path through one inferred edge is inferred.
    pub method: String,
    /// The last edge of that path.
    pub via: EdgeRec,
    /// The node before this one on that path (a start node for one hop). See
    /// [`Walk::chain`].
    pub parent: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Walk {
    /// Nearest first, then by qualified name.
    pub reached: Vec<Reached>,
    /// Every edge seen between walked nodes, unresolved ones excluded.
    pub edges: Vec<EdgeRec>,
    /// Unresolved edges met on the way. Their targets are not walked.
    pub unresolved: Vec<EdgeRec>,
    /// True when `max_nodes` stopped the walk.
    pub truncated: bool,
}

impl Walk {
    /// The edges that lead from a start node to `id`, in that order; empty for
    /// a start node and for a node the walk did not reach.
    pub fn chain(&self, id: &str) -> Vec<EdgeRec> {
        chain_of(&self.reached, id)
    }
}

/// [`Walk::chain`] over any part of a walk that holds the nodes in between.
pub(crate) fn chain_of<'a>(reached: impl IntoIterator<Item = &'a Reached>, id: &str) -> Vec<EdgeRec> {
    let by_id: HashMap<&str, &Reached> = reached.into_iter().map(|r| (r.node.id.as_str(), r)).collect();
    let mut chain = Vec::new();
    let mut at = id;
    while let Some(r) = by_id.get(at) {
        chain.push(r.via.clone());
        at = &r.parent;
    }
    chain.reverse();
    chain
}

fn strength(m: &str) -> u8 {
    match m {
        method::STATIC => 2,
        method::INFERRED => 1,
        _ => 0,
    }
}

fn weaker<'a>(a: &'a str, b: &'a str) -> &'a str {
    if strength(b) < strength(a) {
        b
    } else {
        a
    }
}

/// One hop from `frontier`, as (next node id, edge).
type Step = fn(&dyn GraphStore, &[String]) -> Result<Vec<(String, EdgeRec)>>;

fn hop(
    store: &dyn GraphStore,
    frontier: &[String],
    out: &[EdgeType],
    inn: &[EdgeType],
) -> Result<Vec<(String, EdgeRec)>> {
    let mut next: Vec<(String, EdgeRec)> = Vec::new();
    for e in store.edges(frontier, out, Direction::Out)? {
        next.push((e.to.clone(), e));
    }
    for e in store.edges(frontier, inn, Direction::In)? {
        next.push((e.from.clone(), e));
    }
    next.sort_by(|a, b| {
        (&a.0, a.1.edge_type, &a.1.from, &a.1.to)
            .cmp(&(&b.0, b.1.edge_type, &b.1.from, &b.1.to))
            .then(b.1.confidence.total_cmp(&a.1.confidence))
    });
    Ok(next)
}

/// What the frontier depends on.
fn step_dependencies(store: &dyn GraphStore, frontier: &[String]) -> Result<Vec<(String, EdgeRec)>> {
    hop(store, frontier, &FROM_DEPENDS, &TO_DEPENDS)
}

/// What depends on the frontier.
fn step_dependents(store: &dyn GraphStore, frontier: &[String]) -> Result<Vec<(String, EdgeRec)>> {
    hop(store, frontier, &TO_DEPENDS, &FROM_DEPENDS)
}

/// What a change of the start nodes affects first: what depends on them, and
/// for a table or a queue also the code that fills it. A dropped column breaks
/// the writer as surely as the reader.
fn step_changed(store: &dyn GraphStore, frontier: &[String]) -> Result<Vec<(String, EdgeRec)>> {
    let mut inn = FROM_DEPENDS.to_vec();
    inn.extend([EdgeType::WritesTo, EdgeType::Publishes, EdgeType::DependsOn]);
    hop(store, frontier, &TO_DEPENDS, &inn)
}

/// What depends on a service, after the first step as well.
fn step_affected(store: &dyn GraphStore, frontier: &[String]) -> Result<Vec<(String, EdgeRec)>> {
    let mut inn = FROM_DEPENDS.to_vec();
    inn.push(EdgeType::DependsOn);
    hop(store, frontier, &TO_DEPENDS, &inn)
}

fn step_downstream(store: &dyn GraphStore, frontier: &[String]) -> Result<Vec<(String, EdgeRec)>> {
    hop(store, frontier, &FLOW_FORWARD, &FLOW_BACKWARD)
}

fn step_upstream(store: &dyn GraphStore, frontier: &[String]) -> Result<Vec<(String, EdgeRec)>> {
    hop(store, frontier, &FLOW_BACKWARD, &FLOW_FORWARD)
}

/// Breadth-first walk from `start` using `step` (`first` for the first hop),
/// bounded by depth and node count.
fn walk(store: &dyn GraphStore, start: &[String], first: Step, step: Step, opts: &WalkOptions) -> Result<Walk> {
    let mut out = Walk::default();
    // id -> (confidence, method) of the path that reached it.
    let mut path: HashMap<String, (f64, String)> = start
        .iter()
        .map(|id| (id.clone(), (1.0, method::STATIC.to_string())))
        .collect();
    let mut frontier: Vec<String> = start.to_vec();
    frontier.sort();
    frontier.dedup();
    let mut seen_edges: BTreeSet<(String, String, EdgeType)> = BTreeSet::new();
    // table -> the code the walk came to it from, and how that uses it.
    let mut led_by: HashMap<String, Vec<(String, EdgeType)>> = HashMap::new();
    let mut tables = Tables::new(store);

    for hops in 1..=opts.depth.clamp(1, 6) {
        if frontier.is_empty() || out.truncated {
            break;
        }
        // next id -> (confidence, method, via): the strongest way in at this hop.
        let mut found: BTreeMap<String, (f64, String, EdgeRec)> = BTreeMap::new();
        let step = if hops == 1 { first } else { step };
        let ways = step(store, &frontier)?;
        let touches = |e: &EdgeRec| matches!(e.edge_type, EdgeType::ReadsFrom | EdgeType::WritesTo);
        tables.learn(ways.iter().filter(|(_, e)| touches(e)).map(|(_, e)| e.from.clone()))?;
        for (next, edge) in ways {
            if !seen_edges.insert((edge.from.clone(), edge.to.clone(), edge.edge_type)) {
                continue;
            }
            if edge.method == method::UNRESOLVED {
                out.unresolved.push(edge);
                continue;
            }
            let parent = if next == edge.to { &edge.from } else { &edge.to };
            let Some((parent_conf, parent_method)) = path.get(parent).cloned() else {
                continue;
            };
            out.edges.push(edge.clone());
            let touches = touches(&edge);
            if touches && next == edge.to {
                let by = led_by.entry(next.clone()).or_default();
                by.push((edge.from.clone(), edge.edge_type));
            }
            if path.contains_key(&next) {
                continue;
            }
            let conf = parent_conf.min(edge.confidence);
            let mut how = weaker(&parent_method, &edge.method).to_string();
            // Two pieces of code that meet at a table's name: is it one table?
            if touches && next == edge.from {
                let by = led_by.get(&edge.to).map_or(&[][..], Vec::as_slice);
                let mut one = by.is_empty();
                for (other, used) in by.iter().filter(|(_, used)| *used != edge.edge_type) {
                    one |= match used {
                        EdgeType::WritesTo => tables.same(other, &edge.from)?,
                        _ => tables.same(&edge.from, other)?,
                    };
                }
                if !one {
                    how = weaker(&how, method::INFERRED).to_string();
                }
            }
            let better = found
                .get(&next)
                .is_none_or(|(c, m, _)| (strength(&how), conf) > (strength(m), *c));
            if better {
                found.insert(next, (conf, how, edge));
            }
        }
        let ids: Vec<String> = found.keys().cloned().collect();
        let mut nodes: Vec<NodeRec> = store
            .nodes(&ids)?
            .into_iter()
            .filter(|n| n.kind != kind::UNRESOLVED)
            .collect();
        nodes.sort_by(|a, b| a.qualified_name.cmp(&b.qualified_name).then(a.id.cmp(&b.id)));
        let hubs = hubs_among(store, &nodes, opts.hub_degree);
        frontier.clear();
        for node in nodes {
            if out.reached.len() >= opts.max_nodes {
                out.truncated = true;
                break;
            }
            let Some((confidence, how, via)) = found.remove(&node.id) else {
                continue;
            };
            path.insert(node.id.clone(), (confidence, how.clone()));
            if !hubs.contains(&node.id) {
                frontier.push(node.id.clone());
            }
            let parent = if node.id == via.to { &via.from } else { &via.to };
            out.reached.push(Reached {
                hops,
                confidence,
                method: how,
                parent: parent.clone(),
                via,
                node,
            });
        }
    }
    Ok(out)
}

/// Ids among `nodes` whose stored degree is at or over the hub cut-off. A store
/// without metrics has no hubs.
fn hubs_among(store: &dyn GraphStore, nodes: &[NodeRec], hub_degree: i64) -> BTreeSet<String> {
    let ids: Vec<String> = nodes
        .iter()
        .filter(|n| n.label == NodeLabel::Symbol)
        .map(|n| n.id.clone())
        .collect();
    if ids.is_empty() {
        return BTreeSet::new();
    }
    store
        .metrics(&ids)
        .unwrap_or_default()
        .into_iter()
        .filter(|m| m.degree >= hub_degree)
        .map(|m| m.id)
        .collect()
}

/// Everything the given nodes need in order to work: callees, base classes,
/// referenced symbols, endpoints they call, tables they read, queues they consume.
pub fn dependencies_of(store: &dyn GraphStore, ids: &[String], opts: &WalkOptions) -> Result<Walk> {
    walk(store, ids, step_dependencies, step_dependencies, opts)
}

/// Everything that can be affected by changing the given nodes.
pub fn dependents_of(store: &dyn GraphStore, ids: &[String], opts: &WalkOptions) -> Result<Walk> {
    walk(store, ids, step_dependents, step_dependents, opts)
}

// ---------------------------------------------------------------------------
// Change impact
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize)]
pub struct Impact {
    pub targets: Vec<NodeRec>,
    /// Production symbols that depend on the targets, nearest first.
    pub affected: Vec<Reached>,
    /// Tests that reach the targets. Run these after the change.
    pub tests: Vec<Reached>,
    pub endpoints: Vec<Reached>,
    pub tables: Vec<Reached>,
    pub queues: Vec<Reached>,
    /// Production files of the targets and of everything affected.
    pub files: Vec<String>,
    pub services: Vec<String>,
    /// Services that depend on a target that is a service.
    pub dependent_services: Vec<Reached>,
    /// Calls that carry the name of a target and whose own target the graph
    /// does not know: each may be a caller that is missing above.
    pub same_name: usize,
    /// The first [`SAME_NAME_PLACES`] of them, in source order.
    pub same_name_places: Vec<CallPlace>,
    /// Unresolved edges that leave the targets or were met on the way: places
    /// where the graph does not know what is connected.
    pub unresolved_edges: i64,
    /// Affected symbols that are only reached through an inferred edge.
    pub inferred_paths: usize,
    pub truncated: bool,
}

/// How many calls with a target's name are shown with their place.
pub const SAME_NAME_PLACES: usize = 3;

/// A place in the source that names something the graph could not link.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CallPlace {
    pub name: String,
    pub path: String,
    pub line: i64,
}

/// The unresolved edges that end at the name of a target: `x.render()` where
/// several things are called `render`. In source order.
fn calls_with_the_name(store: &dyn GraphStore, targets: &[NodeRec]) -> Result<Vec<CallPlace>> {
    let names: BTreeSet<&str> = targets
        .iter()
        .filter(|t| t.label == NodeLabel::Symbol && t.kind != kind::MODULE)
        .map(|t| t.name.as_str())
        .collect();
    let ids: Vec<String> = names.iter().map(|n| unresolved_id(n)).collect();
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    // A call inside the target itself is no caller that is missing.
    let own: BTreeSet<&str> = targets.iter().map(|t| t.id.as_str()).collect();
    let mut places: Vec<CallPlace> = store
        .edges(&ids, &FROM_DEPENDS, Direction::In)?
        .into_iter()
        .filter(|e| !own.contains(e.from.as_str()))
        .map(|e| CallPlace {
            name: e.to.strip_prefix("unresolved:").unwrap_or(&e.to).to_string(),
            path: e.evidence_file,
            line: e.start_line,
        })
        .collect();
    places.sort_by(|a, b| (&a.path, a.line, &a.name).cmp(&(&b.path, b.line, &b.name)));
    Ok(places)
}

/// Who is affected by a change to `ids`: dependency edges walked backwards.
pub fn impact(store: &dyn GraphStore, ids: &[String], opts: &WalkOptions) -> Result<Impact> {
    let mut targets: Vec<NodeRec> = store
        .nodes(ids)?
        .into_iter()
        .filter(|n| n.kind != kind::UNRESOLVED)
        .collect();
    targets.sort_by(|a, b| a.qualified_name.cmp(&b.qualified_name).then(a.id.cmp(&b.id)));
    let start: Vec<String> = targets.iter().map(|n| n.id.clone()).collect();
    let found = walk(store, &start, step_changed, step_affected, opts)?;
    let same_name = calls_with_the_name(store, &targets)?;

    let mut out = Impact {
        truncated: found.truncated,
        same_name: same_name.len(),
        same_name_places: same_name.into_iter().take(SAME_NAME_PLACES).collect(),
        ..Impact::default()
    };
    let mut files: BTreeSet<String> = BTreeSet::new();
    let mut services: BTreeSet<String> = BTreeSet::new();
    let mut note = |n: &NodeRec| {
        if !n.is_test {
            if !n.file_path.is_empty() && n.label == NodeLabel::Symbol {
                files.insert(n.file_path.clone());
            }
            if !n.service.is_empty() {
                services.insert(n.service.clone());
            }
        }
    };
    out.unresolved_edges = found.unresolved.len() as i64;
    for t in &targets {
        note(t);
        if t.label == NodeLabel::Symbol {
            out.unresolved_edges += store.unresolved_out(&t.id)?;
        }
    }
    for r in found.reached {
        note(&r.node);
        match r.node.label {
            NodeLabel::ApiEndpoint => out.endpoints.push(r),
            NodeLabel::DbTable => out.tables.push(r),
            NodeLabel::Queue => out.queues.push(r),
            NodeLabel::Service => out.dependent_services.push(r),
            NodeLabel::Symbol if r.node.is_test => out.tests.push(r),
            NodeLabel::Symbol => {
                if r.method != method::STATIC {
                    out.inferred_paths += 1;
                }
                out.affected.push(r);
            }
            _ => {}
        }
    }
    out.targets = targets;
    out.files = files.into_iter().collect();
    out.services = services.into_iter().collect();
    Ok(out)
}

// ---------------------------------------------------------------------------
// Execution flow
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct Trace {
    pub root: NodeRec,
    /// True: what runs after the root (callees, called endpoints and their
    /// handlers, published queues and their consumers). False: what leads to it.
    pub downstream: bool,
    /// Nearest first. `via` is the edge that reached the node and carries the
    /// call site (`evidence_file`, `start_line`).
    pub steps: Vec<Reached>,
    pub unresolved: Vec<EdgeRec>,
    pub truncated: bool,
}

pub fn trace(store: &dyn GraphStore, id: &str, downstream: bool, opts: &WalkOptions) -> Result<Option<Trace>> {
    let Some(root) = store.nodes(&[id.to_string()])?.into_iter().next() else {
        return Ok(None);
    };
    let step: Step = if downstream { step_downstream } else { step_upstream };
    let found = walk(store, std::slice::from_ref(&root.id), step, step, opts)?;
    Ok(Some(Trace {
        root,
        downstream,
        steps: found.reached,
        unresolved: found.unresolved,
        truncated: found.truncated,
    }))
}

// ---------------------------------------------------------------------------
// One-hop dependencies
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
pub struct Deps {
    pub node: NodeRec,
    /// What the node depends on, with the edge that says so.
    pub uses: Vec<(EdgeRec, NodeRec)>,
    /// What depends on the node.
    pub used_by: Vec<(EdgeRec, NodeRec)>,
}

/// Upstream and downstream neighbours of one node (symbol, file, service,
/// endpoint, table or queue) over every edge type except CONTAINS.
pub fn dependencies(store: &dyn GraphStore, id: &str) -> Result<Option<Deps>> {
    let ids = [id.to_string()];
    let Some(node) = store.nodes(&ids)?.into_iter().next() else {
        return Ok(None);
    };
    let mut pairs: Vec<(bool, String, EdgeRec)> = Vec::new(); // (node uses other, other id, edge)
    for e in store.edges(&ids, &[], Direction::Out)? {
        if let Some(from_depends) = e.edge_type.from_depends_on_to() {
            pairs.push((from_depends, e.to.clone(), e));
        }
    }
    for e in store.edges(&ids, &[], Direction::In)? {
        if let Some(from_depends) = e.edge_type.from_depends_on_to() {
            pairs.push((!from_depends, e.from.clone(), e));
        }
    }
    let other_ids: Vec<String> = pairs
        .iter()
        .map(|p| p.1.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    let others: HashMap<String, NodeRec> = store
        .nodes(&other_ids)?
        .into_iter()
        .map(|n| (n.id.clone(), n))
        .collect();
    let mut deps = Deps {
        node,
        uses: Vec::new(),
        used_by: Vec::new(),
    };
    for (uses, other, edge) in pairs {
        let Some(n) = others.get(&other) else { continue };
        if uses {
            deps.uses.push((edge, n.clone()));
        } else {
            deps.used_by.push((edge, n.clone()));
        }
    }
    let order = |a: &(EdgeRec, NodeRec), b: &(EdgeRec, NodeRec)| {
        (a.0.edge_type, &a.1.qualified_name, &a.1.id).cmp(&(b.0.edge_type, &b.1.qualified_name, &b.1.id))
    };
    deps.uses.sort_by(order);
    deps.used_by.sort_by(order);
    Ok(Some(deps))
}

// ---------------------------------------------------------------------------
// Names to nodes
// ---------------------------------------------------------------------------

/// The labels of what is not a symbol, in the order they are tried, each with
/// the words an answer (or a person) puts in front of its name.
const RESOURCES: [(NodeLabel, &[&str]); 4] = [
    (NodeLabel::Service, &["service"]),
    (NodeLabel::ApiEndpoint, &["endpoint", "route"]),
    (NodeLabel::DbTable, &["table"]),
    (NodeLabel::Queue, &["queue", "topic", "exchange"]),
];

/// The services, endpoints, tables or queues of that name.
pub(crate) fn resources_named(store: &dyn GraphStore, label: NodeLabel, text: &str) -> Result<Vec<NodeRec>> {
    Ok(store
        .nodes_by_label(label, 100_000)?
        .into_iter()
        .filter(|n| n.kind != kind::UNRESOLVED)
        .filter(|n| n.name.eq_ignore_ascii_case(text) || n.qualified_name.eq_ignore_ascii_case(text))
        .collect())
}

/// True when an edge other than CONTAINS starts or ends at the node.
fn has_edges(store: &dyn GraphStore, id: &str) -> Result<bool> {
    let ids = [id.to_string()];
    Ok(!store.edges(&ids, &[], Direction::Out)?.is_empty() || !store.edges(&ids, &[], Direction::In)?.is_empty())
}

/// Turn what a user or an agent typed into graph nodes. Tried in order: a
/// symbol id, qualified name or name; a file path (its symbols); a service
/// name; an endpoint (`GET /orders/{}`), table or queue name, also with its
/// kind in front (`table orders`, as the answers print it). The first kind
/// that matches wins, with one exception: a name that only fits a module (a
/// file) is often meant for the service, table or queue of that name, so those
/// are given too, and first when they have edges and the module has none.
pub fn resolve_targets(store: &dyn GraphStore, text: &str) -> Result<Vec<NodeRec>> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let hits = store.find(text)?;
    if !hits.is_empty() {
        let ids: Vec<String> = hits.into_iter().map(|h| h.id).collect();
        let mut nodes = store.nodes(&ids)?;
        nodes.sort_by(|a, b| a.is_test.cmp(&b.is_test).then(a.qualified_name.cmp(&b.qualified_name)));
        if nodes.iter().all(|n| n.kind == kind::MODULE) {
            let mut resources = Vec::new();
            for (label, _) in RESOURCES {
                resources.extend(resources_named(store, label, text)?);
            }
            if !resources.is_empty() {
                let mut linked = false;
                for n in &resources {
                    linked = linked || has_edges(store, &n.id)?;
                }
                for n in &nodes {
                    linked = linked && !has_edges(store, &n.id)?;
                }
                let (mut first, then) = if linked { (resources, nodes) } else { (nodes, resources) };
                first.extend(then);
                return Ok(first);
            }
        }
        return Ok(nodes);
    }
    // A node of any label by its id.
    let by_id = store.nodes(&[text.to_string()])?;
    if !by_id.is_empty() {
        return Ok(by_id);
    }
    let path = text.trim_start_matches("./");
    if store.file_info(path)?.is_some() {
        let symbols = store.symbols_in_file(path)?;
        let (modules, rest): (Vec<NodeRec>, Vec<NodeRec>) = symbols.into_iter().partition(|n| n.kind == kind::MODULE);
        return Ok(if rest.is_empty() { modules } else { rest });
    }
    for (label, _) in RESOURCES {
        let found = resources_named(store, label, text)?;
        if !found.is_empty() {
            return Ok(found);
        }
    }
    if let Some((word, name)) = text.split_once(' ') {
        for (label, words) in RESOURCES {
            if words.iter().any(|w| w.eq_ignore_ascii_case(word)) {
                return resources_named(store, label, name.trim());
            }
        }
    }
    Ok(Vec::new())
}
