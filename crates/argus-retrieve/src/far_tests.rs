//! Tests that lead to a thing over more steps than a walk goes. That a walk of a few
//! steps met no test does not say that there is none, and a reader takes it for that.

use crate::ontology::{explore, has_message, ways_within, Bounds, Certainty, Derived, Given, Rule};
use crate::traverse::{fixtures_among, has_tests_by_name, tests_by_name, uses_by_tests, way_from, Reached};
use anyhow::Result;
use argus_core::{kind, method, Direction, EdgeRec, EdgeType, NodeLabel, NodeRec};
use argus_store::GraphStore;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Calls, requests and messages between a test and the thing at most.
const MOST_STEPS: usize = 8;

/// The tests of a thing: those that a walk met, and those that are further away.
#[derive(Debug, Default)]
pub(crate) struct AllTests {
    /// Those that run it: by calls and requests, or by another use that the walk went along.
    pub tests: Vec<Reached>,
    /// Those that are linked to it through a message, the nearest first. Whether they run it is not
    /// known.
    pub by_message: Vec<Reached>,
    /// The ids of the fixtures among `by_message`: they serve the tests beside them.
    pub fixtures: HashSet<String>,
    /// The walk met none that runs the thing.
    pub is_far: bool,
    /// What is known behind the walk. Its tests are in the lists above.
    pub far: FarTests,
    /// A message is sent from here, to tests or to something else.
    is_sent: bool,
}

/// The tests that a walk `met` on its way from the things with these ids, over what it `reached`, and
/// apart from them those that are linked to a thing through a message. Where the walk met none that runs
/// one, those further away are looked for, of what `is_code`.
pub(crate) fn all_tests(
    store: &dyn GraphStore,
    ids: &[String],
    met: &[&Reached],
    reached: &[Reached],
    is_code: bool,
) -> Result<AllTests> {
    let by_id: HashMap<&str, &Reached> = reached.iter().map(|r| (r.node.id.as_str(), r)).collect();
    let mut all = AllTests::default();
    let mut doubts = Vec::new();
    for r in met {
        let way = way_from(r, &by_id);
        if has_message(way.iter().map(|r| &r.via)) {
            all.by_message.push((*r).clone());
        } else {
            doubts.extend(Doubt::of(&way));
            all.tests.push((*r).clone());
        }
    }
    all.is_far = all.tests.is_empty();
    let is_linked = !all.by_message.is_empty();
    let is_unsure = !doubts.is_empty() && !store.nodes_by_label(NodeLabel::Queue, 1)?.is_empty();
    if is_linked || is_unsure || all.is_far && is_code {
        let met: HashSet<&str> = met.iter().map(|r| r.node.id.as_str()).collect();
        let far = far_tests(store, ids, &met)?;
        let linked = only_linked(store, ids, &doubts, &far)?;
        if is_linked || all.is_far || !linked.is_empty() {
            let (linked, tests): (Vec<Reached>, Vec<Reached>) =
                all.tests.into_iter().partition(|r| linked.contains(&r.node.id));
            all.tests = tests;
            // How far away a test is that sends the message is known behind the walk.
            let waiting = linked.into_iter().filter(|r| !far.by_message.contains(&r.node.id));
            all.by_message.extend(waiting);
            all.add(store, far, &met, reached)?;
        }
    }
    Ok(all)
}

/// Why a test that a walk met by no message need not run the thing.
struct Doubt<'a> {
    test: &'a str,
    /// It shares a table with the thing.
    by_table: bool,
    /// The steps of its way that only name the next one.
    naming: Vec<&'a Reached>,
}

impl<'a> Doubt<'a> {
    fn of(way: &[&'a Reached]) -> Option<Self> {
        let has = |t: EdgeType| way.iter().any(|r| r.via.edge_type == t);
        let by_table = has(EdgeType::WritesTo) && has(EdgeType::ReadsFrom);
        let naming: Vec<&Reached> = way.iter().copied().filter(|r| r.only_names()).collect();
        let test = way.first()?.node.id.as_str();
        (by_table || !naming.is_empty()).then_some(Doubt { test, by_table, naming })
    }
}

/// The ids of those tests that a message links to a thing with one of these `ids`, and nothing that says
/// more.
fn only_linked(store: &dyn GraphStore, ids: &[String], doubts: &[Doubt], far: &FarTests) -> Result<HashSet<String>> {
    if far.by_message.is_empty() {
        return Ok(HashSet::new());
    }
    let named = Named::by(store, doubts)?;
    let by_calls = far.ways.iter().filter(|(id, _)| !far.by_message.contains(*id));
    let running: HashSet<&String> = by_calls.flat_map(|(_, way)| way.iter().map(|e| &e.from)).collect();
    let is_linked = |d: &&Doubt| {
        let is_unsure = d.by_table || d.naming.iter().any(|r| !named.is_used(&r.parent, &running));
        // Where what is named is told as a test itself, the one that names it stays beside it.
        let waits = |r: &&Reached| !far.ways.contains_key(&r.parent) && named.waits(r, ids);
        is_unsure && far.by_message.contains(d.test) || d.naming.iter().any(waits)
    };
    Ok(doubts.iter().filter(is_linked).map(|d| d.test.to_string()).collect())
}

/// Both ends of the steps that only name the next one.
struct Named {
    nodes: HashMap<String, NodeRec>,
    /// The links to the queues that they take messages from, by their id.
    takes: HashMap<String, Vec<EdgeRec>>,
}

impl Named {
    fn by(store: &dyn GraphStore, doubts: &[Doubt]) -> Result<Self> {
        let naming = doubts.iter().flat_map(|d| &d.naming);
        let ids: BTreeSet<&String> = naming.flat_map(|r| [&r.node.id, &r.parent]).collect();
        let ids: Vec<String> = ids.into_iter().cloned().collect();
        let mut takes: HashMap<String, Vec<EdgeRec>> = HashMap::new();
        let taken = store.edges(&ids, &[EdgeType::Consumes], Direction::Out)?.into_iter();
        for e in taken.filter(|e| e.method != method::UNRESOLVED) {
            takes.entry(e.from.clone()).or_default().push(e);
        }
        let nodes = store.nodes(&ids)?.into_iter().map(|n| (n.id.clone(), n)).collect();
        Ok(Named { nodes, takes })
    }

    fn taken_by(&self, id: &str) -> &[EdgeRec] {
        self.takes.get(id).map_or(&[], Vec::as_slice)
    }

    /// Whether to name what has this id is to use it. A constant is used, and test code that is `running` the
    /// thing is handed to somebody who calls it: a thread, or the runner. What takes a message waits for one.
    fn is_used(&self, id: &str, running: &HashSet<&String>) -> bool {
        let is_run = |n: &NodeRec| n.kind == kind::CONSTANT || n.is_test && running.contains(&n.id);
        self.nodes.get(id).is_some_and(is_run) && self.taken_by(id).is_empty()
    }

    /// Whether what this step names waits for a message before it gets to one of these `ids`: test code that
    /// takes one, a loop that takes them, or a callback, which the lines that take the message name.
    fn waits(&self, r: &Reached, ids: &[String]) -> bool {
        let Some(n) = self.nodes.get(&r.parent) else {
            return false;
        };
        // A line above a function says that somebody calls it with a message, as a test can do.
        let is_loop = |e: &EdgeRec| stands_in(e, n) && e.start_line > n.start_line;
        let is_behind = !ids.contains(&n.id) && self.taken_by(&n.id).iter().any(|e| n.is_test || is_loop(e));
        let mut taken = self.taken_by(&n.id).iter().chain(self.taken_by(&r.node.id));
        is_behind || taken.any(|e| has_line_of(e, &r.via))
    }
}

/// Whether the line that says so of an edge is one of this code.
fn stands_in(e: &EdgeRec, n: &NodeRec) -> bool {
    n.file_path == e.evidence_file && (n.start_line..=n.end_line).contains(&e.start_line)
}

/// Whether the lines that say so of `e` hold the line of `other`.
fn has_line_of(e: &EdgeRec, other: &EdgeRec) -> bool {
    e.evidence_file == other.evidence_file && (e.start_line..=e.end_line).contains(&other.start_line)
}

impl AllTests {
    /// Adds what is known behind the walk: all that are linked through a message, and of those that run the
    /// thing all where the walk met none, else those that it `met` on a way through a message.
    fn add(
        &mut self,
        store: &dyn GraphStore,
        mut far: FarTests,
        met: &HashSet<&str>,
        reached: &[Reached],
    ) -> Result<()> {
        self.is_far = self.tests.is_empty();
        let mut told: HashSet<String> = self.tests.iter().map(|r| r.node.id.clone()).collect();
        for r in std::mem::take(&mut far.tests) {
            if far.by_message.contains(&r.node.id) {
                self.by_message.push(r);
            } else if (self.is_far || met.contains(r.node.id.as_str())) && told.insert(r.node.id.clone()) {
                self.tests.push(r);
            }
        }
        // Each is told once, by its shortest way.
        self.by_message.sort_by_key(|r| r.hops);
        self.by_message.retain(|r| told.insert(r.node.id.clone()));
        self.fixtures = fixtures_among(store, self.by_message.iter().map(|r| &r.node))?;
        self.is_sent = far.is_sent_on || reached.iter().any(|r| r.node.label == NodeLabel::Queue);
        self.far = far;
        Ok(())
    }

    /// Whether there can be more `tests`, where more or nothing lies `beyond` the walk.
    pub(crate) fn can_be_more(&self, beyond: bool) -> bool {
        match self.is_far {
            true => self.far.is_cut || self.far.more_by_calls,
            false => beyond,
        }
    }

    /// The same for `by_message`. Who takes a message that is sent here is found by the walk alone.
    pub(crate) fn can_be_more_by_message(&self, beyond: bool) -> bool {
        self.far.is_cut || self.is_sent && beyond
    }
}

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

/// The tests that lead to one of the things with these ids. A test that a walk `met` is one of them where it
/// runs the thing, also when other test code calls it: else a message on its other way would be all.
fn far_tests(store: &dyn GraphStore, ids: &[String], met: &HashSet<&str>) -> Result<FarTests> {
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
    let runs = |f: &Derived| met.contains(f.from.as_str()) && !has_message(&f.premises);
    let tests = found.facts.iter().filter(|f| is_test(&f.from));
    for fact in tests.filter(|f| !no_tests.has(&f.from) || runs(f)) {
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
        out.is_sent_on = takers_of(store, &sent)?.iter().any(|e| !known.contains(&e.from));
    }
    Ok(out)
}

/// Who takes the messages that these links send, as links to the queue.
fn takers_of<'a>(store: &dyn GraphStore, sent: impl IntoIterator<Item = &'a EdgeRec>) -> Result<Vec<EdgeRec>> {
    let sent = sent.into_iter().filter(|e| e.method != method::UNRESOLVED);
    let queues: BTreeSet<String> = sent.map(|e| e.to.clone()).collect();
    let queues: Vec<String> = queues.into_iter().collect();
    let mut takes = store.edges(&queues, &[EdgeType::Consumes], Direction::In)?;
    takes.retain(|e| e.method != method::UNRESOLVED);
    Ok(takes)
}

/// The ids of test code that leads to a thing and is not told as a test.
#[derive(Debug)]
pub(crate) struct NoTests {
    /// What only serves other test code.
    pub helpers: HashSet<String>,
    /// What gets there over tests that are told themselves, and by no calls beside them: a `main` at
    /// the end of the file.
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
        let in_tests = nodes.values().filter(|n| n.is_test && has_tests_by_name(&n.file_path));
        let named = tests_by_name(store, in_tests)?;
        let runs_one = |f: &Derived| f.before_a_message().iter().any(|id| *id != f.to && named.contains(*id));
        let running = ways.iter().filter(|f| !named.contains(&f.from) && runs_one(f));
        mains.extend(running.map(|f| f.from.clone()));
        for f in ways.iter().filter(|f| !has_message(&f.premises) && !runs_one(f)) {
            mains.remove(&f.from);
        }
        helpers.retain(|id| !named.contains(id) && !mains.contains(id));
    }
    Ok(NoTests { helpers, mains })
}

/// Test code that leads to the thing by one of these `ways` and serves a test that sends a message.
/// The test calls it to send the message, and the way that is known of the test need not lead over
/// that call. Or it takes the message, a fake worker: no way leads over the code that starts it.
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
    let mut takes = takers_of(store, sent.filter(|e| e.edge_type == EdgeType::Publishes))?;
    takes.retain(|e| from.contains(e.from.as_str()));
    helpers.extend(started_by_tests(store, &takes, &from, nodes)?);
    Ok(helpers)
}

/// The ids of test code that `takes` a message and that other test code starts. The queue calls a
/// callback. A fake worker is called, or its name is handed to a thread: by a test that leads `from`
/// itself to the thing, by a fixture, by a set-up function of Python, or by a function that other test
/// code calls. What is only named elsewhere is a test of its own: `test("mails an order", mailsAnOrder)`
/// hands it to the runner, and so does `parametrize("check", [mails_an_order])`.
fn started_by_tests(
    store: &dyn GraphStore,
    takes: &[EdgeRec],
    from: &HashSet<&str>,
    nodes: &HashMap<String, NodeRec>,
) -> Result<HashSet<String>> {
    let taking: BTreeSet<&str> = takes.iter().map(|e| e.from.as_str()).collect();
    let taking: Vec<NodeRec> = taking.into_iter().filter_map(|id| nodes.get(id)).cloned().collect();
    let uses = uses_by_tests(store, &taking)?;
    let users: Vec<NodeRec> = uses.iter().map(|(user, ..)| user.clone()).collect();
    let fixtures = fixtures_among(store, users.iter())?;
    let is_top_level = |n: &NodeRec| n.kind == kind::MODULE;
    let calls = uses_by_tests(store, &users)?.into_iter();
    let calls = calls.filter(|(user, _, e)| e.edge_type == EdgeType::Calls && !is_top_level(user));
    let called: HashSet<String> = calls.map(|(_, used, _)| used).collect();
    let is_known = |n: &NodeRec| from.contains(n.id.as_str()) || fixtures.contains(&n.id) || called.contains(&n.id);
    let runs = |n: &NodeRec| is_known(n) || is_set_up(n);
    let callbacks = callbacks_among(takes, nodes);
    let started = uses.iter().filter(|(user, used, e)| {
        let is_called = e.edge_type == EdgeType::Calls || callbacks.contains(used.as_str());
        is_called || !is_top_level(user) && runs(user)
    });
    Ok(started.map(|(_, used, _)| used.clone()).collect())
}

/// A function that a test runner of Python calls by itself before the tests of a module, a class or a
/// method: `setup_module` of pytest, `setUp` of unittest. What it starts by name serves those tests.
fn is_set_up(n: &NodeRec) -> bool {
    const NAMES: [&str; 8] = [
        "setUp",
        "setUpClass",
        "setUpModule",
        "asyncSetUp",
        "setup_module",
        "setup_class",
        "setup_method",
        "setup_function",
    ];
    n.file_path.ends_with(".py") && NAMES.contains(&n.name.as_str())
}

/// The ids of code that is handed to a queue as a callback: the line that says that it `takes` a message
/// is none of its own.
fn callbacks_among<'a>(takes: &'a [EdgeRec], nodes: &HashMap<String, NodeRec>) -> HashSet<&'a str> {
    let is_handed = |e: &&EdgeRec| nodes.get(&e.from).is_some_and(|n| !stands_in(e, n));
    takes.iter().filter(is_handed).map(|e| e.from.as_str()).collect()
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
