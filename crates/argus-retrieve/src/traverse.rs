//! Bounded traversals over the stored graph: change impact, execution flow,
//! one-hop dependencies, and turning a name into nodes.

mod to_run;

use crate::components;
use crate::far_tests::{all_tests, AllTests};
use crate::may_run::{
    calls_of_bases, calls_of_constructors, forks, may_run, same_methods, step, tell_bases, Fork, ThroughBases,
};
use crate::members::is_type;
use crate::names::{display_name, family};
use crate::ontology::Tables;
use crate::pack::guessed;
use crate::resources::{each_once, others_of_the_name};
use crate::roles::Roles;
use crate::schema::bare_graph_name;
use crate::second_names;
use crate::whole_type::{one_of_each, other_places, other_places_of_each};
use anyhow::Result;
use argus_core::{file_id, kind, method, unresolved_id, Direction, EdgeRec, EdgeType, NodeLabel, NodeRec};
use argus_store::GraphStore;
use serde::Serialize;
use std::cell::RefCell;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

pub(crate) use to_run::{fixtures_among, has_tests_by_name, tests_by_name, uses_by_tests};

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
    /// Tests that are reached at most, and as many of everything else.
    pub max_nodes: usize,
    /// A node that was not a start node and has at least this many neighbours
    /// is reported but not expanded: everything is near a hub. Where the walk goes
    /// to who uses a thing, only a node with as many users is one.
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

impl Reached {
    /// Whether it only names the node before it, or makes an object of the class of that.
    pub(crate) fn only_names(&self) -> bool {
        let is_link = self.via.from == self.parent || self.via.to == self.parent;
        self.via.edge_type == EdgeType::References || !is_link
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Walk {
    /// Nearest first, then by qualified name.
    pub reached: Vec<Reached>,
    /// Every edge seen between walked nodes, unresolved ones excluded.
    pub edges: Vec<EdgeRec>,
    /// Unresolved edges met on the way. Their targets are not walked.
    pub unresolved: Vec<EdgeRec>,
    /// True when `max_nodes` cut what a step found.
    pub truncated: bool,
    /// Which of the two it cut: tests, or everything else, behind which the walk ends.
    #[serde(skip)]
    cut: (bool, bool),
    /// What was reached and not followed: all of the last step ...
    #[serde(skip)]
    last: Vec<String>,
    /// ... and the hubs of the steps before it.
    #[serde(skip)]
    hubs: Vec<String>,
    /// Test code that other test code uses.
    #[serde(skip)]
    helpers: HashSet<String>,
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
    let way = by_id.get(id).map_or(Vec::new(), |r| way_from(r, &by_id));
    way.into_iter().rev().map(|r| r.via.clone()).collect()
}

/// What was reached, and what lies between it and a start. Each node is passed once: where a start was
/// reached itself, the way would go round for ever.
pub(crate) fn way_from<'a>(r: &'a Reached, by_id: &HashMap<&str, &'a Reached>) -> Vec<&'a Reached> {
    let mut way = Vec::new();
    let mut passed: HashSet<&str> = HashSet::new();
    let mut at = Some(r);
    while let Some(r) = at.filter(|r| passed.insert(&r.node.id)) {
        way.push(r);
        at = by_id.get(r.parent.as_str()).copied();
    }
    way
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

/// Callers of the same method of a type above that a flow follows. More of them would
/// take the place of what is known.
const FEW_CALLERS: usize = 20;

/// One hop from `frontier`, as (next node id, edge).
type Step<'a> = &'a dyn Fn(&dyn GraphStore, &[String]) -> Result<Vec<(String, EdgeRec)>>;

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

/// What depends on the frontier, and who makes the objects whose constructor is in it.
fn step_users(store: &dyn GraphStore, frontier: &[String]) -> Result<Vec<(String, EdgeRec)>> {
    let mut next = step_dependents(store, frontier)?;
    next.extend(who_makes(store, &store.nodes(frontier)?)?);
    Ok(next)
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
    let mut next = hop(store, frontier, &TO_DEPENDS, &inn)?;
    next.extend(who_makes(store, &store.nodes(frontier)?)?);
    Ok(next)
}

/// Who makes an object, for each of `nodes` that is the constructor which runs for it.
fn who_makes(store: &dyn GraphStore, nodes: &[NodeRec]) -> Result<Vec<(String, EdgeRec)>> {
    let calls = calls_of_constructors(store, nodes)?.into_iter();
    Ok(calls.map(|call| (call.from.clone(), call)).collect())
}

/// What runs after the frontier. A call of a method that one type below has as well may
/// run that one. Of several none is picked: those are put into `open`.
fn step_downstream(
    store: &dyn GraphStore,
    frontier: &[String],
    open: &RefCell<Vec<Fork>>,
) -> Result<Vec<(String, EdgeRec)>> {
    let mut next = hop(store, frontier, &FLOW_FORWARD, &FLOW_BACKWARD)?;
    let calls: Vec<EdgeRec> = next.iter().map(|(_, e)| e.clone()).collect();
    for fork in forks(store, &calls)? {
        let fork = fork.without_fakes();
        let mut is_open = false;
        for call in &fork.calls {
            match fork.choices(call).as_slice() {
                [] => {}
                [only] => next.push((only.id.clone(), step(call, &only.id))),
                _ => is_open = true,
            }
        }
        if is_open {
            open.borrow_mut().push(fork);
        }
    }
    Ok(next)
}

/// What runs after the start. A method of an interface has no calls of its own: what runs
/// is the one of a type below.
fn step_from_start(
    store: &dyn GraphStore,
    start: &[String],
    open: &RefCell<Vec<Fork>>,
) -> Result<Vec<(String, EdgeRec)>> {
    let mut below = Vec::new();
    let nodes = store.nodes(start)?;
    let mut same = same_methods(store, &nodes, false)?;
    for named in &nodes {
        let fork = Fork::at(named, same.remove(&named.id).unwrap_or_default()).without_fakes();
        match fork.runs.as_slice() {
            [] => {}
            [only] => below.push((only.id.clone(), may_run(&named.id, only))),
            _ => open.borrow_mut().push(fork),
        }
    }
    let mut next = step_downstream(store, start, open)?;
    next.extend(below);
    Ok(next)
}

/// What leads to the frontier, and what may run it by a call of the same method of a type
/// above. Where such callers are many none is followed: they are put into `open`.
fn step_upstream(
    store: &dyn GraphStore,
    frontier: &[String],
    open: &RefCell<Vec<(NodeRec, ThroughBases)>>,
) -> Result<Vec<(String, EdgeRec)>> {
    let mut next = hop(store, frontier, &FLOW_BACKWARD, &FLOW_FORWARD)?;
    let nodes = store.nodes(frontier)?;
    next.extend(who_makes(store, &nodes)?);
    let mut through: BTreeMap<String, Vec<EdgeRec>> = BTreeMap::new();
    for (id, call) in calls_of_bases(store, &nodes)? {
        through.entry(id).or_default().push(call);
    }
    for (id, calls) in through {
        if calls.len() <= FEW_CALLERS {
            next.extend(calls.iter().map(|call| (call.from.clone(), step(call, &id))));
        } else if let Some(node) = nodes.iter().find(|n| n.id == id) {
            open.borrow_mut().push((node.clone(), ThroughBases::of(store, calls)?));
        }
    }
    Ok(next)
}

/// What a walk looks for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Goal {
    /// Who uses the start.
    Users,
    /// What the start uses, or what runs before or after it.
    Others,
}

/// True for a step from a test to a table, a queue or an endpoint. A test that runs a
/// function and fills a table does not tell that the function has to do with the table.
fn is_of_a_test_only(e: &EdgeRec, tests: &HashSet<String>) -> bool {
    let kinds = [EdgeType::ExposesApi, EdgeType::WritesTo, EdgeType::Publishes];
    kinds.contains(&e.edge_type) && tests.contains(&e.from)
}

/// The first `room` of `nodes` by their `weight` and then by name, and whether some were left out.
fn first_of_these<W: Ord>(nodes: Vec<NodeRec>, room: usize, weight: impl Fn(&NodeRec) -> W) -> (Vec<NodeRec>, bool) {
    let mut nodes = nodes;
    let is_cut = nodes.len() > room;
    if is_cut {
        nodes.sort_by(by_name);
        nodes.sort_by_key(weight);
        nodes.truncate(room);
    }
    (nodes, is_cut)
}

fn by_name(a: &NodeRec, b: &NodeRec) -> std::cmp::Ordering {
    (&a.qualified_name, &a.id).cmp(&(&b.qualified_name, &b.id))
}

/// Breadth-first walk from `start` using `step` (`first` for the first hop),
/// bounded by depth and by the number of nodes. Tests have a number of their own: there
/// can be hundreds of them, and they say nothing about who else uses the start.
fn walk(
    store: &dyn GraphStore,
    start: &[String],
    first: Step,
    step: Step,
    goal: Goal,
    opts: &WalkOptions,
) -> Result<Walk> {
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
    let mut tests: HashSet<String> = HashSet::new();
    // table -> the code the walk came to it from, and how that uses it.
    let mut led_by: HashMap<String, Vec<(String, EdgeType)>> = HashMap::new();
    let mut tables = Tables::new(store);

    let last = opts.depth.clamp(1, 6);
    for hops in 1..=last {
        if frontier.is_empty() || out.cut.1 {
            break;
        }
        // next id -> (confidence, method, via): the strongest way in at this hop.
        let mut found: BTreeMap<String, (f64, String, EdgeRec)> = BTreeMap::new();
        let mut does_more_than_name: BTreeSet<String> = BTreeSet::new();
        let step = if hops == 1 { first } else { step };
        let ways = step(store, &frontier)?;
        let touches = |e: &EdgeRec| matches!(e.edge_type, EdgeType::ReadsFrom | EdgeType::WritesTo);
        tables.learn(ways.iter().filter(|(_, e)| touches(e)).map(|(_, e)| e.from.clone()))?;
        for (next, edge) in ways {
            if !seen_edges.insert((edge.from.clone(), edge.to.clone(), edge.edge_type)) {
                continue;
            }
            if goal == Goal::Users && is_of_a_test_only(&edge, &tests) {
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
            if edge.edge_type != EdgeType::References {
                does_more_than_name.insert(next.clone());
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
        let nodes = store.nodes(&ids)?.into_iter().filter(|n| n.kind != kind::UNRESOLVED);
        let (of_tests, others): (Vec<NodeRec>, Vec<NodeRec>) = nodes.partition(|n| n.is_test);
        // What is sure comes before a guess. Hundreds can name a class as the type of
        // something: who calls it says more.
        let weight = |n: &NodeRec| {
            let how = found.get(&n.id).map_or(0, |(_, how, _)| strength(how));
            (Reverse(how), !does_more_than_name.contains(&n.id))
        };
        let room = |reached: usize| opts.max_nodes.saturating_sub(reached);
        let (of_tests, tests_cut) = first_of_these(of_tests, room(tests.len()), weight);
        let (mut nodes, others_cut) = first_of_these(others, room(out.reached.len() - tests.len()), weight);
        out.cut = (out.cut.0 || tests_cut, others_cut);
        out.truncated |= tests_cut || others_cut;
        tests.extend(of_tests.iter().map(|n| n.id.clone()));
        nodes.extend(of_tests);
        nodes.sort_by(by_name);
        // Nobody goes on from the last step.
        let hubs = match hops < last && !others_cut {
            true => hubs_among(store, &nodes, step, goal, opts.hub_degree)?,
            false => BTreeSet::new(),
        };
        frontier.clear();
        for node in nodes {
            let Some((confidence, how, via)) = found.remove(&node.id) else {
                continue;
            };
            path.insert(node.id.clone(), (confidence, how.clone()));
            let list = match hubs.contains(&node.id) {
                true => &mut out.hubs,
                false => &mut frontier,
            };
            list.push(node.id.clone());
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
    out.last = frontier;
    Ok(out)
}

/// Ids among `nodes` whose stored degree is at or over the hub cut-off. A store
/// without metrics has no hubs. That degree counts what a function calls as well: who
/// calls very much can have one user, and that is worth to be known.
fn hubs_among(
    store: &dyn GraphStore,
    nodes: &[NodeRec],
    step: Step,
    goal: Goal,
    hub_degree: i64,
) -> Result<BTreeSet<String>> {
    let symbols = nodes.iter().filter(|n| n.label == NodeLabel::Symbol);
    let ids: Vec<String> = symbols.map(|n| n.id.clone()).collect();
    if ids.is_empty() {
        return Ok(BTreeSet::new());
    }
    let metrics = store.metrics(&ids).unwrap_or_default().into_iter();
    let near: Vec<String> = metrics.filter(|m| m.degree >= hub_degree).map(|m| m.id).collect();
    if near.is_empty() || goal != Goal::Users {
        return Ok(near.into_iter().collect());
    }
    let mut users: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (user, e) in step(store, &near)? {
        let used = if user == e.to { e.from } else { e.to };
        users.entry(used).or_default().insert(user);
    }
    let is_many = |n: usize| n as i64 >= hub_degree;
    users.retain(|_, users| is_many(users.len()));
    // Tests have a number of their own.
    let all: BTreeSet<String> = users.values().flatten().cloned().collect();
    let all: Vec<String> = all.into_iter().collect();
    let tests: HashSet<String> = store
        .nodes(&all)?
        .into_iter()
        .filter(|n| n.is_test)
        .map(|n| n.id)
        .collect();
    users.retain(|_, users| is_many(users.iter().filter(|user| !tests.contains(*user)).count()));
    Ok(users.into_keys().collect())
}

/// What depends on the start of a walk and was not reached by it.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Beyond {
    /// The walk ended where it had as many nodes that are no test as it may have.
    pub stopped: bool,
    /// More code that is no test, or an endpoint, a table or a queue.
    pub code: bool,
    /// More tests. Behind more code there can be some, so nobody knows their number then.
    pub tests: bool,
    /// More lies behind the last step.
    pub last_step: bool,
    /// What very many use and was not followed for that, where more lies behind it.
    pub hubs: Vec<NodeRec>,
    /// More tests than are listed can be linked to the start through a message.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub tests_by_message: bool,
}

/// Looks one step behind the ends of a walk to who uses `start`: whether what it found is all.
fn beyond(store: &dyn GraphStore, start: &[String], found: &Walk, step: Step) -> Result<Beyond> {
    let (tests_cut, is_cut) = found.cut;
    let mut out = Beyond {
        stopped: is_cut,
        code: is_cut,
        tests: is_cut || tests_cut,
        ..Beyond::default()
    };
    let ends: Vec<String> = found.last.iter().chain(&found.hubs).cloned().collect();
    if is_cut || ends.is_empty() {
        return Ok(out);
    }
    let reached = || found.reached.iter().map(|r| &r.node);
    let known: HashSet<&str> = start
        .iter()
        .chain(reached().map(|n| &n.id))
        .map(String::as_str)
        .collect();
    let tests: HashSet<String> = reached().filter(|n| n.is_test).map(|n| n.id.clone()).collect();
    let mut ways = step(store, &ends)?;
    ways.retain(|(next, e)| {
        e.method != method::UNRESOLVED && !known.contains(next.as_str()) && !is_of_a_test_only(e, &tests)
    });
    let new: BTreeSet<String> = ways.iter().map(|(next, _)| next.clone()).collect();
    let new: Vec<String> = new.into_iter().collect();
    let new: HashMap<String, bool> = store.nodes(&new)?.into_iter().map(|n| (n.id, n.is_test)).collect();
    let mut hubs: BTreeSet<&str> = BTreeSet::new();
    for (next, e) in &ways {
        let Some(is_test) = new.get(next) else { continue };
        out.code |= !is_test;
        out.tests = true;
        let end = if next == &e.to { &e.from } else { &e.to };
        match found.hubs.contains(end) {
            true => _ = hubs.insert(end),
            false => out.last_step = true,
        }
    }
    out.hubs = reached().filter(|n| hubs.contains(n.id.as_str())).cloned().collect();
    Ok(out)
}

/// Everything the given nodes need in order to work: callees, base classes,
/// referenced symbols, endpoints they call, tables they read, queues they consume.
pub fn dependencies_of(store: &dyn GraphStore, ids: &[String], opts: &WalkOptions) -> Result<Walk> {
    walk(store, ids, &step_dependencies, &step_dependencies, Goal::Others, opts)
}

/// Everything that can be affected by changing the given nodes.
pub fn dependents_of(store: &dyn GraphStore, ids: &[String], opts: &WalkOptions) -> Result<Walk> {
    dependents_of_parts(store, ids, ids, opts)
}

/// [`dependents_of`] for `parts`: things that are asked about, and what belongs to them.
/// `asked` has the ids of the first. Who makes an object runs the constructor of its class:
/// he uses that when it is asked about, and else the class.
pub(crate) fn dependents_of_parts(
    store: &dyn GraphStore,
    parts: &[String],
    asked: &[String],
    opts: &WalkOptions,
) -> Result<Walk> {
    let first = |store: &dyn GraphStore, start: &[String]| {
        let mut next = step_dependents(store, start)?;
        next.extend(who_makes(store, &store.nodes(asked)?)?);
        Ok(next)
    };
    walk(store, parts, &first, &step_users, Goal::Users, opts)
}

/// What else depends on `parts` than what [`dependents_of_parts`] found.
pub(crate) fn beyond_dependents(store: &dyn GraphStore, parts: &[String], found: &Walk) -> Result<Beyond> {
    beyond(store, parts, found, &step_users)
}

// ---------------------------------------------------------------------------
// What belongs to a node
// ---------------------------------------------------------------------------

/// True for a class, an interface or a type: what can have methods of its own.
pub(crate) fn holds_members(n: &NodeRec) -> bool {
    n.label == NodeLabel::Symbol && is_type(&n.kind)
}

/// These nodes, and after them what belongs to them, each once: the methods of a
/// class, an interface or a type, wherever they are written, and all that is written in a
/// file. Who calls a method of a class uses the class, though no edge leads to the class
/// itself.
pub(crate) fn with_members(store: &dyn GraphStore, nodes: &[NodeRec]) -> Result<Vec<NodeRec>> {
    let elsewhere = other_places(store, nodes)?;
    let written = written_beside(store, nodes.iter().chain(&elsewhere))?;
    members_among(store, nodes, elsewhere, &written)
}

/// [`with_members`] for each of `nodes` by itself. The graph is read once for all of them:
/// thousands of files can have a type of one name.
pub(crate) fn members_of_each(store: &dyn GraphStore, nodes: &[NodeRec]) -> Result<Vec<Vec<NodeRec>>> {
    let elsewhere = other_places_of_each(store, nodes)?;
    let written = written_beside(store, nodes.iter().chain(elsewhere.iter().flatten()))?;
    let each = nodes.iter().zip(elsewhere);
    each.map(|(node, elsewhere)| members_among(store, std::slice::from_ref(node), elsewhere, &written))
        .collect()
}

fn is_module(n: &NodeRec) -> bool {
    n.label == NodeLabel::Symbol && n.kind == kind::MODULE
}

/// What is written in the files of those that have something belonging to them.
fn written_beside<'n>(
    store: &dyn GraphStore,
    nodes: impl Iterator<Item = &'n NodeRec>,
) -> Result<HashMap<String, Vec<NodeRec>>> {
    let has_members = |n: &&NodeRec| is_module(n) || n.label == NodeLabel::File || holds_members(n);
    let paths: BTreeSet<&str> = nodes.filter(has_members).map(|n| n.file_path.as_str()).collect();
    store.symbols_of_files(&paths.into_iter().collect::<Vec<_>>())
}

fn members_among(
    store: &dyn GraphStore,
    nodes: &[NodeRec],
    elsewhere: Vec<NodeRec>,
    written: &HashMap<String, Vec<NodeRec>>,
) -> Result<Vec<NodeRec>> {
    let mut parts = nodes.to_vec();
    parts.extend(elsewhere.iter().cloned());
    let mut known: BTreeSet<String> = parts.iter().map(|n| n.id.clone()).collect();
    for node in nodes.iter().chain(&elsewhere) {
        let is_file = is_module(node) || node.label == NodeLabel::File;
        if !is_file && !holds_members(node) {
            continue;
        }
        let path = node.file_path.as_str();
        if is_module(node) {
            // Its imports hang at the file.
            let file = store.nodes(&[file_id(path)])?;
            parts.extend(file.into_iter().filter(|n| known.insert(n.id.clone())));
        }
        let inside = format!("{}.", node.qualified_name);
        let own = written.get(path).into_iter().flatten();
        let own = own.filter(|n| is_file || n.qualified_name.starts_with(&inside));
        parts.extend(own.filter(|n| known.insert(n.id.clone())).cloned());
    }
    Ok(parts)
}

/// The files that import a file of which everything is among `parts`. One with a
/// symbol that `reached` found right behind them is left out: it is named there.
fn importers(store: &dyn GraphStore, parts: &[NodeRec], reached: &[Reached]) -> Result<Vec<Reached>> {
    let ids: BTreeSet<&str> = parts.iter().map(|n| n.id.as_str()).collect();
    let has_file = |n: &&NodeRec| matches!(n.label, NodeLabel::Symbol | NodeLabel::File) && !n.file_path.is_empty();
    let paths: BTreeSet<&str> = parts.iter().filter(has_file).map(|n| n.file_path.as_str()).collect();
    let mut whole: Vec<String> = Vec::new();
    let written = store.symbols_of_files(&paths.iter().copied().collect::<Vec<_>>())?;
    for path in &paths {
        let mut written = written.get(*path).into_iter().flatten();
        let is_part = |n: &NodeRec| n.kind == kind::MODULE || ids.contains(n.id.as_str());
        if written.all(is_part) {
            whole.push(file_id(path));
        }
    }
    if whole.is_empty() {
        return Ok(Vec::new());
    }
    let near = reached.iter().filter(|r| r.hops == 1);
    let named: BTreeSet<&str> = near.map(|r| r.node.file_path.as_str()).collect();
    let mut edges = store.edges(&whole, &[EdgeType::Imports], Direction::In)?;
    edges.sort_by(|a, b| (&a.evidence_file, a.start_line, &a.to).cmp(&(&b.evidence_file, b.start_line, &b.to)));
    edges.dedup_by(|a, b| a.from == b.from);
    let from: Vec<String> = edges.iter().map(|e| e.from.clone()).collect();
    let nodes = store.nodes(&from)?;
    let nodes: HashMap<&str, &NodeRec> = nodes.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut out = Vec::new();
    for via in edges {
        let Some(node) = nodes.get(via.from.as_str()).copied() else {
            continue;
        };
        let path = node.file_path.as_str();
        if via.method == method::UNRESOLVED || paths.contains(path) || named.contains(path) {
            continue;
        }
        out.push(Reached {
            node: node.clone(),
            hops: 1,
            confidence: via.confidence,
            method: via.method.clone(),
            parent: via.to.clone(),
            via,
        });
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Change impact
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize)]
pub struct Impact {
    pub targets: Vec<NodeRec>,
    /// What belongs to the targets and changes with them: see [`with_members`].
    #[serde(skip)]
    pub members: Vec<NodeRec>,
    /// Production symbols that depend on the targets, nearest first.
    pub affected: Vec<Reached>,
    /// Tests to run after the change: all that the walk met. Where it met none that runs a target:
    /// before them the nearest that lead to one by calls or requests.
    pub tests: Vec<Reached>,
    /// Those that are linked to a target through a message, among `tests` and further away: whether they
    /// run it is not known.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tests_by_message: Vec<Reached>,
    /// The `tests` that run a target are further away than the walk went.
    #[serde(skip)]
    pub(crate) is_far: bool,
    /// The ids of the fixtures among `tests_by_message`: they serve the tests beside them.
    #[serde(skip)]
    pub(crate) fixtures: HashSet<String>,
    /// How many of `tests_by_message` rest on a guess, and on which.
    #[serde(skip)]
    pub(crate) guessed: Option<String>,
    /// Test code that depends on the targets and only serves tests: fixtures, helpers, fakes.
    /// The tests that use it are in `tests`.
    pub test_helpers: Vec<Reached>,
    /// What lies between the targets and tests that are further away than the walk went.
    #[serde(skip)]
    pub(crate) between: Vec<Reached>,
    /// The links from each test to a target that were looked for behind the walk, by the id of the test.
    #[serde(skip)]
    pub(crate) ways: HashMap<String, Vec<EdgeRec>>,
    pub endpoints: Vec<Reached>,
    pub tables: Vec<Reached>,
    pub queues: Vec<Reached>,
    /// Files that import a target that is a whole file, without a use that the
    /// graph has seen.
    pub importers: Vec<Reached>,
    /// Production files of the targets and of everything affected.
    pub files: Vec<String>,
    pub services: Vec<String>,
    /// Services that depend on a target that is a service.
    pub dependent_services: Vec<Reached>,
    /// Calls that carry the name of a target and whose own target the graph
    /// does not know: each may be a caller that is missing above.
    pub same_name: usize,
    /// How many of them carry which name, the rarest name first.
    pub same_name_counts: Vec<(String, usize)>,
    /// The first [`SAME_NAME_PLACES`] of them, by name in that order and then in
    /// source order.
    pub same_name_places: Vec<CallPlace>,
    /// Who calls the same method of a type that a target extends or implements: each may
    /// run the target. They are not in `affected`, where only edges lead.
    pub through_bases: ThroughBases,
    /// The methods of the same name in the types that extend or implement the type of a
    /// target.
    pub same_below: Vec<NodeRec>,
    /// Unresolved edges that leave the targets or were met on the way: places
    /// where the graph does not know what is connected.
    pub unresolved_edges: i64,
    /// Affected symbols that are only reached through an inferred edge.
    pub inferred_paths: usize,
    pub truncated: bool,
    /// What depends on the targets and is not listed.
    pub beyond: Beyond,
}

impl Impact {
    /// Tells `all` the tests of the targets. `met` has the ids of those that the walk met, over what it
    /// `reached`.
    fn tell_tests(
        &mut self,
        store: &dyn GraphStore,
        all: AllTests,
        met: &HashSet<String>,
        reached: &[Reached],
    ) -> Result<()> {
        if !all.by_message.is_empty() {
            let on_the_way = reached.iter().chain(&all.far.between);
            let mut marked: Vec<Reached> = all.by_message.iter().chain(on_the_way).cloned().collect();
            tell_bases(store, marked.iter_mut().map(|r| &mut r.via))?;
            let marked: Vec<&Reached> = marked.iter().collect();
            self.guessed = guessed(&marked[..all.by_message.len()], &marked);
        }
        // Where nothing lies behind its last step, the walk met all tests that lead there by calls. Beside a
        // message a helper can be one more: the test that names it is told by the message then.
        let has_more = self.beyond.tests || !all.by_message.is_empty();
        let by_calls = all.tests.iter().filter(|r| has_more || met.contains(&r.node.id));
        // What a message links is told as a test, also where other test code uses it.
        let walked: HashSet<&String> = reached.iter().map(|r| &r.node.id).collect();
        let linked = all.by_message.iter().filter(|r| walked.contains(&r.node.id));
        self.tests = by_calls.chain(linked).cloned().collect();
        self.is_far = all.is_far && !all.far.between.is_empty();
        self.beyond.tests_by_message = all.can_be_more_by_message(self.beyond.tests);
        self.beyond.tests = all.can_be_more(self.beyond.tests);
        self.tests_by_message = all.by_message;
        self.fixtures = all.fixtures;
        (self.between, self.ways) = (all.far.between, all.far.ways);
        Ok(())
    }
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

/// The unresolved edges that end at the name of one of `things`: `x.render()` where several
/// things are called `render`. A function of Python is not called from Rust, so only those of
/// languages that can call it are given.
pub(crate) fn open_uses(store: &dyn GraphStore, things: &[NodeRec]) -> Result<Vec<EdgeRec>> {
    let mut families: BTreeMap<String, BTreeSet<&str>> = BTreeMap::new();
    for n in things {
        if n.label == NodeLabel::Symbol && n.kind != kind::MODULE {
            let of_name = families.entry(unresolved_id(&n.name)).or_default();
            of_name.insert(family(&n.file_path));
        }
    }
    if families.is_empty() {
        return Ok(Vec::new());
    }
    // Most names have no such call, and then there is no node to look for its links.
    let ids: Vec<String> = families.keys().cloned().collect();
    let ids: Vec<String> = store.nodes(&ids)?.into_iter().map(|n| n.id).collect();
    let mut uses = store.edges(&ids, &FROM_DEPENDS, Direction::In)?;
    uses.retain(|e| families[&e.to].contains(family(&e.evidence_file)));
    Ok(uses)
}

/// The places of [`open_uses`] of the targets, in source order.
fn calls_with_the_name(store: &dyn GraphStore, targets: &[NodeRec]) -> Result<Vec<CallPlace>> {
    // A call inside the target itself is no caller that is missing.
    let own: BTreeSet<&str> = targets.iter().map(|t| t.id.as_str()).collect();
    let mut places: Vec<CallPlace> = open_uses(store, targets)?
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

/// How many of these places carry which name, the rarest name first.
fn counted_by_name(places: &[CallPlace]) -> Vec<(String, usize)> {
    let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
    for p in places {
        *counts.entry(&p.name).or_default() += 1;
    }
    let mut counts: Vec<(String, usize)> = counts.into_iter().map(|(name, n)| (name.to_string(), n)).collect();
    counts.sort_by(|a, b| (a.1, &a.0).cmp(&(b.1, &b.0)));
    counts
}

/// Who is affected by a change to `ids`: dependency edges walked backwards, from
/// the methods of a class and from all that is in a file as well.
pub fn impact(store: &dyn GraphStore, ids: &[String], opts: &WalkOptions) -> Result<Impact> {
    let mut targets: Vec<NodeRec> = store
        .nodes(ids)?
        .into_iter()
        .filter(|n| n.kind != kind::UNRESOLVED)
        .collect();
    targets.sort_by(|a, b| a.qualified_name.cmp(&b.qualified_name).then(a.id.cmp(&b.id)));
    let mut parts = with_members(store, &targets)?;
    let start: Vec<String> = parts.iter().map(|n| n.id.clone()).collect();
    let first = |store: &dyn GraphStore, start: &[String]| {
        let mut next = step_changed(store, start)?;
        next.extend(who_makes(store, &targets)?);
        Ok(next)
    };
    let mut found = walk(store, &start, &first, &step_affected, Goal::Users, opts)?;
    found.follow_tests(store, &start, opts.max_nodes)?;
    let beyond = beyond(store, &start, &found, &step_affected)?;
    let mut same_name = calls_with_the_name(store, &parts)?;
    let same_name_counts = counted_by_name(&same_name);
    let place_of: HashMap<&str, usize> = same_name_counts
        .iter()
        .enumerate()
        .map(|(i, (n, _))| (n.as_str(), i))
        .collect();
    same_name.sort_by_key(|p| place_of.get(p.name.as_str()).copied());

    let mut out = Impact {
        truncated: found.truncated,
        beyond,
        same_name: same_name.len(),
        same_name_places: same_name.into_iter().take(SAME_NAME_PLACES).collect(),
        importers: importers(store, &parts, &found.reached)?,
        ..Impact::default()
    };
    out.same_name_counts = same_name_counts;
    // Who is known to use a part is told already.
    let near = found.reached.iter().filter(|r| r.hops == 1).map(|r| &r.node.id);
    let told: BTreeSet<&String> = start.iter().chain(near).collect();
    let calls = calls_of_bases(store, &parts)?.into_iter().map(|(_, call)| call);
    out.through_bases = ThroughBases::of(store, calls.filter(|e| !told.contains(&e.from)).collect())?;
    let below = same_methods(store, &targets, false)?.into_values().flatten();
    let below: BTreeMap<(String, String), NodeRec> =
        below.map(|n| ((n.qualified_name.clone(), n.id.clone()), n)).collect();
    out.same_below = below.into_values().collect();
    let mut files: BTreeSet<String> = BTreeSet::new();
    let mut services: BTreeSet<String> = BTreeSet::new();
    let mut note = |n: &NodeRec| {
        if !n.is_test {
            if !n.file_path.is_empty() && matches!(n.label, NodeLabel::Symbol | NodeLabel::File) {
                files.insert(n.file_path.clone());
            }
            if !n.service.is_empty() {
                services.insert(n.service.clone());
            }
        }
    };
    out.importers.iter().for_each(|r| note(&r.node));
    out.unresolved_edges = found.unresolved.len() as i64;
    parts.iter().for_each(&mut note);
    let symbols = parts.iter().filter(|p| p.label == NodeLabel::Symbol);
    let symbols: Vec<String> = symbols.map(|p| p.id.clone()).collect();
    let leaving = store.edges(&symbols, &[], Direction::Out)?.into_iter();
    out.unresolved_edges += leaving.filter(|e| e.method == method::UNRESOLVED).count() as i64;
    let is_test = |r: &&Reached| r.node.label == NodeLabel::Symbol && r.node.is_test;
    let met = found.reached.iter().filter(is_test);
    let met: Vec<&Reached> = met.filter(|r| !found.is_helper(&r.node.id)).collect();
    let tests = all_tests(store, &start, &met, &found.reached, true)?;
    let met: HashSet<String> = met.iter().map(|r| r.node.id.clone()).collect();
    out.tell_tests(store, tests, &met, &found.reached)?;
    for r in std::mem::take(&mut found.reached) {
        note(&r.node);
        match r.node.label {
            NodeLabel::ApiEndpoint => out.endpoints.push(r),
            NodeLabel::DbTable => out.tables.push(r),
            NodeLabel::Queue => out.queues.push(r),
            NodeLabel::Service => out.dependent_services.push(r),
            NodeLabel::Symbol if found.is_helper(&r.node.id) => out.test_helpers.push(r),
            // They are told already.
            NodeLabel::Symbol if r.node.is_test => {}
            NodeLabel::Symbol => {
                if r.method != method::STATIC {
                    out.inferred_paths += 1;
                }
                out.affected.push(r);
            }
            _ => {}
        }
    }
    if !out.tests_by_message.is_empty() {
        let tests: HashSet<&String> = out.tests.iter().map(|r| &r.node.id).collect();
        out.test_helpers.retain(|r| !tests.contains(&r.node.id));
    }
    out.members = parts.split_off(targets.len());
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
    /// Of a table: those of its name in other schemas, to which the flow leads too.
    #[serde(skip)]
    pub also: Vec<NodeRec>,
    /// True: what runs after the root (callees, called endpoints and their
    /// handlers, published queues and their consumers). False: what leads to it.
    pub downstream: bool,
    /// Nearest first. `via` is the edge that reached the node and carries the
    /// call site (`evidence_file`, `start_line`).
    pub steps: Vec<Reached>,
    /// Calls on the way that may run one of several methods. Which one is not in the
    /// source, so none of them is followed.
    pub forks: Vec<Fork>,
    /// Methods on the way that many may run who call the same method of a type above:
    /// too many to follow.
    pub through_bases: Vec<(NodeRec, ThroughBases)>,
    pub unresolved: Vec<EdgeRec>,
    pub truncated: bool,
}

pub fn trace(store: &dyn GraphStore, id: &str, downstream: bool, opts: &WalkOptions) -> Result<Option<Trace>> {
    let Some(root) = store.nodes(&[id.to_string()])?.into_iter().next() else {
        return Ok(None);
    };
    let also = others_of_the_name(store, &root)?;
    let start: Vec<String> = std::iter::once(&root).chain(&also).map(|n| n.id.clone()).collect();
    let start = start.as_slice();
    let (forks, through_bases) = (RefCell::new(Vec::new()), RefCell::new(Vec::new()));
    let found = if downstream {
        let first = |store: &dyn GraphStore, start: &[String]| step_from_start(store, start, &forks);
        let step = |store: &dyn GraphStore, frontier: &[String]| step_downstream(store, frontier, &forks);
        walk(store, start, &first, &step, Goal::Others, opts)?
    } else {
        let step = |store: &dyn GraphStore, frontier: &[String]| step_upstream(store, frontier, &through_bases);
        walk(store, start, &step, &step, Goal::Others, opts)?
    };
    let mut told: Vec<Fork> = Vec::new();
    for fork in forks.into_inner() {
        match told.iter_mut().find(|f| f.named.id == fork.named.id) {
            // Called on `self` in a type below, a method may run fewer others.
            Some(known) if known.runs.len() < fork.runs.len() => *known = fork,
            Some(_) => {}
            None => told.push(fork),
        }
    }
    Ok(Some(Trace {
        root,
        also,
        downstream,
        steps: found.reached,
        forks: told,
        through_bases: through_bases.into_inner(),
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
    /// What belongs to the node, whose edges are given too: see [`with_members`]. Of a table
    /// those of its name in other schemas.
    #[serde(skip)]
    pub members: Vec<NodeRec>,
    /// What the node depends on, with the edge that says so.
    pub uses: Vec<(EdgeRec, NodeRec)>,
    /// What depends on the node.
    pub used_by: Vec<(EdgeRec, NodeRec)>,
    /// Calls that carry its name and whose own target the graph does not know, as in
    /// [`Impact`].
    pub same_name: usize,
    pub same_name_counts: Vec<(String, usize)>,
    pub same_name_places: Vec<CallPlace>,
    /// Who calls the same method of a type above, as in [`Impact`].
    pub through_bases: ThroughBases,
}

/// Upstream and downstream neighbours of one node (symbol, file, service,
/// endpoint, table or queue) over every edge type except CONTAINS. The edges of
/// what belongs to it are its edges too; those between its parts are not given. The tables of
/// one name in several schemas are one.
pub fn dependencies(store: &dyn GraphStore, id: &str) -> Result<Option<Deps>> {
    let Some(node) = store.nodes(&[id.to_string()])?.into_iter().next() else {
        return Ok(None);
    };
    let mut parts = with_members(store, std::slice::from_ref(&node))?;
    parts.extend(others_of_the_name(store, &node)?);
    let mut same_name = calls_with_the_name(store, &parts)?;
    let same_name_counts = counted_by_name(&same_name);
    same_name.sort_by_key(|p| same_name_counts.iter().position(|(name, _)| *name == p.name));
    let of_bases = calls_of_bases(store, &parts)?.into_iter().map(|(_, call)| call);
    let of_bases: Vec<EdgeRec> = of_bases.collect();
    let members = parts.split_off(1);
    let ids: Vec<String> = std::iter::once(&node).chain(&members).map(|n| n.id.clone()).collect();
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
    let made = who_makes(store, std::slice::from_ref(&node))?;
    pairs.extend(made.into_iter().map(|(from, call)| (false, from, call)));
    if !members.is_empty() {
        let own: BTreeSet<&str> = ids.iter().map(String::as_str).collect();
        pairs.retain(|(_, other, _)| !own.contains(other.as_str()));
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
        members,
        uses: Vec::new(),
        used_by: Vec::new(),
        same_name: same_name.len(),
        same_name_counts,
        same_name_places: same_name.into_iter().take(SAME_NAME_PLACES).collect(),
        through_bases: ThroughBases::default(),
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
    if deps.node.label == NodeLabel::DbTable && !deps.members.is_empty() {
        // Who reads one and who writes one.
        each_once(&mut deps.used_by);
        each_once(&mut deps.uses);
    }
    // Who is known to use a part is told already.
    let known = deps.used_by.iter().map(|(_, n)| &n.id).chain(&ids);
    let known: BTreeSet<&String> = known.collect();
    let of_bases = of_bases.into_iter().filter(|call| !known.contains(&call.from));
    deps.through_bases = ThroughBases::of(store, of_bases.collect())?;
    Ok(Some(deps))
}

/// The node of the file when `nodes` are the several things written in one file,
/// as [`resolve_targets`] gives them for a path; otherwise `nodes`.
pub fn as_one_file(store: &dyn GraphStore, nodes: Vec<NodeRec>) -> Result<Vec<NodeRec>> {
    let path = match nodes.as_slice() {
        [first, _, ..] if nodes.iter().all(|n| n.file_path == first.file_path) => first.file_path.clone(),
        _ => return Ok(nodes),
    };
    let given: BTreeSet<&str> = nodes.iter().map(|n| n.id.as_str()).collect();
    let written = store.symbols_of_file(&path)?;
    let is_given = |n: &NodeRec| n.kind == kind::MODULE || given.contains(n.id.as_str());
    let file = match written.iter().all(is_given) {
        true => store.nodes(&[file_id(&path)])?,
        false => Vec::new(),
    };
    Ok(if file.is_empty() { nodes } else { file })
}

// ---------------------------------------------------------------------------
// Names to nodes
// ---------------------------------------------------------------------------

/// The labels of what is not a symbol, in the order they are tried, each with
/// the words an answer (or a person) puts in front of its name.
pub(crate) const RESOURCES: [(NodeLabel, &[&str]); 4] = [
    (NodeLabel::Service, &["service"]),
    (NodeLabel::ApiEndpoint, &["endpoint", "route"]),
    (NodeLabel::DbTable, &["table"]),
    (NodeLabel::Queue, &["queue", "topic", "exchange"]),
];

/// The services, endpoints, tables or queues of that name. The label `:Person` of a graph
/// database is found as `Person` too.
pub(crate) fn resources_named(store: &dyn GraphStore, label: NodeLabel, text: &str) -> Result<Vec<NodeRec>> {
    let is_called = |n: &NodeRec| {
        n.name.eq_ignore_ascii_case(text)
            || n.qualified_name.eq_ignore_ascii_case(text)
            || label == NodeLabel::DbTable && bare_graph_name(&n.name) == Some(text)
    };
    let mut nodes = store.nodes_by_label(label, 100_000)?;
    nodes.retain(|n| n.kind != kind::UNRESOLVED && is_called(n));
    Ok(nodes)
}

/// True when an edge other than CONTAINS starts or ends at the node.
fn has_edges(store: &dyn GraphStore, id: &str) -> Result<bool> {
    let ids = [id.to_string()];
    Ok(!store.edges(&ids, &[], Direction::Out)?.is_empty() || !store.edges(&ids, &[], Direction::In)?.is_empty())
}

/// Turn what a user or an agent typed into graph nodes. Tried in order: a
/// resource with its kind in front (`table orders`, as the answers print it); a
/// symbol id, qualified name or name; a file path (its symbols); a symbol the
/// way a title prints it (`shop/cart.py: Cart.total`); a service name; an
/// endpoint (`GET /orders/{}`), table or queue name; the tag of a component; the name that
/// another file has for something. The first kind that matches wins, with one exception: a name that only fits a module (a
/// file) is often meant for the service, table or queue of that name, so those
/// are given too, and first when they have edges and the module has none.
pub fn resolve_targets(store: &dyn GraphStore, text: &str) -> Result<Vec<NodeRec>> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    // First, because the part of a migration that makes it is called `table orders` too.
    if let Some((word, name)) = text.split_once(' ') {
        for (label, words) in RESOURCES {
            if words.iter().any(|w| w.eq_ignore_ascii_case(word)) {
                let found = resources_named(store, label, name.trim())?;
                if !found.is_empty() {
                    return Ok(found);
                }
            }
        }
    }
    let hits = store.find(text)?;
    if !hits.is_empty() {
        let ids: Vec<String> = hits.into_iter().map(|h| h.id).collect();
        let mut nodes = one_of_each(store, store.nodes(&ids)?)?;
        let place = |n: &NodeRec| (n.is_test, n.qualified_name.clone(), n.file_path.clone(), n.id.clone());
        nodes.sort_by_cached_key(place);
        if nodes.len() > 1 {
            let roles = Roles::read(store)?;
            nodes.sort_by_key(|n| roles.place(n));
        }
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
    if let Some((path, name)) = path.split_once(": ") {
        if store.file_info(path)?.is_some() {
            let mut inside = store.symbols_in_file(path)?;
            inside.retain(|n| display_name(n) == name.trim());
            return Ok(inside);
        }
    }
    for (label, _) in RESOURCES {
        let found = resources_named(store, label, text)?;
        if !found.is_empty() {
            return Ok(found);
        }
    }
    let found = components::called(store, text)?;
    match found.is_empty() {
        true => second_names::called(store, text),
        false => Ok(found),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_way_that_leads_round_has_an_end() {
        let link = |from: &str, to: &str| Reached {
            node: NodeRec::bare(from, NodeLabel::Symbol, from, from, kind::FUNCTION),
            hops: 1,
            confidence: 1.0,
            method: method::STATIC.to_string(),
            via: EdgeRec {
                from: from.to_string(),
                to: to.to_string(),
                edge_type: EdgeType::Calls,
                confidence: 1.0,
                method: method::STATIC.to_string(),
                evidence_file: "a.py".to_string(),
                start_line: 1,
                end_line: 1,
            },
            parent: to.to_string(),
        };
        let (told, made) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let round = [link("a", "b"), link("b", "c"), link("c", "a")];
            let way = chain_of(&round, "a").into_iter();
            told.send(way.map(|e| e.from).collect::<Vec<String>>())
        });
        let way = made.recv_timeout(std::time::Duration::from_secs(10));
        assert_eq!(way.expect("the way ends"), ["c", "b", "a"]);
    }
}
