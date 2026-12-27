//! Which tests reach a thing.

use super::answers::*;
use super::forms::Form;
use super::impact::{helpers_on_the_way, through_data};
use super::links::{is_common, is_open, reach_of_fixture, Loose};
use super::{candidate, count_of, first_of, step, steps, Answer, Asking, Row, Step, Subject};
use crate::far_tests::no_tests_among;
use crate::may_run::calls_of_bases;
use crate::names::display_name;
use crate::ontology::{has_message, ways_within, Bounds, Certainty, Derived, Given, Rule};
use crate::users::is_property;
use anyhow::Result;
use argus_core::{fact, kind, Direction, EdgeRec, EdgeType, FactSite, NodeLabel, NodeRec};
use std::collections::{BTreeMap, HashMap, HashSet};
use NodeLabel::{ApiEndpoint, DbTable, File, Symbol};

/// More callers without a known target than this say that the name is used for
/// many things; their tests are not looked for.
const MOST_CALLERS: usize = 40;

pub(super) fn tests(a: &mut Asking, x: &Subject) -> Result<Answer> {
    if x.node.kind == kind::CONSTANT {
        return tests_of_users(a, x);
    }
    // An endpoint and a table are covered through the code behind them.
    let mut starts = x.parts.clone();
    if x.node.label != Symbol && x.node.label != File {
        let edges = a.store.edges(
            &x.ids(),
            &[EdgeType::ExposesApi, EdgeType::ReadsFrom, EdgeType::WritesTo],
            Direction::In,
        )?;
        starts = a
            .nodes(edges.iter().filter(|e| !is_open(&e.method)).map(|e| e.from.clone()))?
            .into_values()
            .collect();
        starts.sort_by(|a, b| a.id.cmp(&b.id));
        a.note(format!(
            "Tests of {} are tests of the code that {} it: {}.",
            x.name(),
            if x.node.label == DbTable {
                "reads or writes"
            } else {
                "handles"
            },
            first_of(&told_apart(&starts.iter().collect::<Vec<_>>(), &x.node), 6)
        ));
    }
    let direct: HashSet<String> = starts.iter().filter(|n| n.is_test).map(|n| n.id.clone()).collect();
    let ids: Vec<String> = starts
        .iter()
        .filter(|n| n.label == Symbol)
        .map(|n| n.id.clone())
        .collect();
    let covers = a.derive(Rule::Covers, &ids, Given::To, &a.bounds(Rule::Covers))?;
    let mut flow_from = ids.clone();
    if x.node.label == ApiEndpoint {
        flow_from.push(x.node.id.clone());
    }
    let bounds = Bounds {
        steps: 8,
        ..a.bounds(Rule::FlowsTo)
    };
    let to = Given::To;
    let flows = ways_within(to, bounds, |bounds| a.derive(Rule::FlowsTo, &flow_from, to, bounds))?;
    let mut nodes = facts_nodes(a, &covers.facts)?;
    nodes.extend(facts_nodes(a, &flows.facts)?);
    let is_test = |id: &str| nodes.get(id).is_some_and(|n| n.is_test);
    let fixtures = a.fixtures_among(&nodes)?;
    // Test code that only serves other test code is a helper, not a test.
    let ways = covers.facts.iter().chain(&flows.facts).chain(&flows.replaced);
    let mut no_tests = no_tests_among(a.store, ways, &nodes)?;
    no_tests.helpers.extend(fixtures.iter().map(|f| f.symbol_id.clone()));
    let left_out: HashSet<&str> = covers
        .facts
        .iter()
        .chain(&flows.facts)
        .map(|f| f.from.as_str())
        .filter(|id| no_tests.helpers.contains(*id))
        .collect();
    let is_told = |f: &&Derived| is_test(&f.from) && !no_tests.has(&f.from);
    let rows_of = |facts: &[&Derived]| {
        let row = |f: &&Derived| {
            let test = nodes.get(&f.from)?;
            let text = |steps| {
                format!(
                    "{} reaches it in {steps} steps, through {}",
                    display_name(test),
                    passing(f, &nodes, false)
                )
            };
            Some((f.certainty, derived_row(f, test, &nodes, text)))
        };
        let mut rows: Vec<(Certainty, Row)> = facts.iter().filter_map(row).collect();
        nearest_first(&mut rows);
        rows
    };
    let mut by_calls: Vec<&Derived> = covers.facts.iter().filter(is_told).collect();
    let mut seen: HashSet<&str> = by_calls.iter().map(|f| f.from.as_str()).collect();
    seen.extend(direct.iter().map(String::as_str));
    let further = flows
        .facts
        .iter()
        .filter(is_told)
        .filter(|f| !seen.contains(f.from.as_str()));
    let (by_message, others): (Vec<&Derived>, Vec<&Derived>) = further.partition(|f| has_message(&f.premises));
    let (longer, by_request): (Vec<&Derived>, Vec<&Derived>) = others
        .into_iter()
        .partition(|f| f.premises.iter().all(|p| p.edge_type == EdgeType::Calls));
    // More calls than `covers` follows. Next to a test that leads there through a message they are
    // told as well: else the answer would say that no test gets there by calls.
    if !by_message.is_empty() || flows.replaced.iter().any(|f| is_told(&f)) {
        by_calls.extend(longer);
    }
    let (rows, far, sent) = (rows_of(&by_calls), rows_of(&by_request), rows_of(&by_message));
    // A test that only leads there through a message is not among these: that it names the thing as
    // well says more.
    let mut known: HashSet<String> = covers
        .facts
        .iter()
        .chain(flows.facts.iter().filter(|f| !has_message(&f.premises)))
        .map(|f| f.from.clone())
        .collect();
    known.extend(ids.iter().cloned());
    let for_all = fixtures.iter().filter(|f| f.detail == fact::AUTOUSE);
    let (for_all, sending_for_all): (Vec<&NodeRec>, Vec<&NodeRec>) = for_all
        .filter_map(|f| nodes.get(&f.symbol_id))
        .partition(|n| known.contains(&n.id));
    let unknown = if x.node.label == Symbol {
        a.unknown_uses(x, &known, |_, test| test)?
    } else {
        Unknown::default()
    };
    // What covers it may also come through a call with no known target.
    let between: Vec<NodeRec> = covers
        .facts
        .iter()
        .filter_map(|f| nodes.get(&f.from))
        .filter(|n| !is_common(&n.file_path, &n.name))
        .cloned()
        .collect();
    let onward: Vec<Loose> = a
        .loose_calls(&between, &known, false)?
        .into_iter()
        .filter(|l| l.from.is_test)
        .collect();
    let named = a.named_in_tests(x, &known)?;
    let handed = a.handed_on(x, &known)?;
    // Other code can call it without a known target too, and have tests.
    let elsewhere: Vec<Loose> = if x.node.label == Symbol {
        a.loose_calls(std::slice::from_ref(&x.node), &known, true)?
            .into_iter()
            .filter(|l| !l.from.is_test)
            .collect()
    } else {
        Vec::new()
    };
    let calls: BTreeMap<String, Step> = elsewhere
        .iter()
        .map(|l| {
            let step = Step {
                text: format!("{} calls {}, target not known", display_name(&l.from), l.name),
                path: l.path.clone(),
                line: l.line,
                certainty: Certainty::Unknown,
                guess: None,
            };
            (l.from.id.clone(), step)
        })
        .collect();
    let beyond = if calls.len() <= MOST_CALLERS {
        a.reaching(&calls, &known, Certainty::Unknown, "which calls something of this name")?
    } else {
        Vec::new()
    };
    let through_base = a.tests_through_bases(x, &known)?;
    let all: Vec<(Certainty, Row)> = rows.iter().chain(&far).cloned().collect();
    let Told { certain, maybe, why } = told(&all, &nodes, &x.node);
    let open = unknown.any()
        || !sent.is_empty()
        || !through_base.is_empty()
        || !onward.is_empty()
        || !named.rows.is_empty()
        || !for_all.is_empty()
        || !sending_for_all.is_empty()
        || !handed.is_empty()
        || !elsewhere.is_empty()
        || a.stopped;
    let places = told(&named.rows, &named.nodes, &x.node).certain;
    let senders = told(&sent, &nodes, &x.node);
    let over = match senders.certain.is_empty() {
        true => format!(", {}", senders.why.over()),
        false => String::new(),
    };
    let senders: Vec<String> = senders.certain.into_iter().chain(senders.maybe).collect();
    let mut headline = match (certain.len(), maybe.len()) {
        (0, 0) if !senders.is_empty() => format!(
            "The graph knows no test that reaches {} through calls, but {} to it through a message{over}: {}. Whether \
             the code behind the message runs then is not known.",
            x.name(),
            count_of(senders.len(), "test leads", "tests lead"),
            first_of(&senders, HEADLINE_NAMES)
        ),
        (0, 0) if !places.is_empty() => format!(
            "The graph knows no test that reaches {} through calls, but test code {} it{}: {}.",
            x.name(),
            if is_property(&x.node) { "reads" } else { "names" },
            match places.len() {
                1 => String::new(),
                n => format!(" in {n} places"),
            },
            first_of(&places, HEADLINE_NAMES)
        ),
        (0, 0) => format!(
            "The graph knows no test that reaches {}{}.",
            x.name(),
            if is_property(&x.node) {
                ", a property: who reads it is not known"
            } else {
                ""
            }
        ),
        (0, m) => format!(
            "The graph knows no test that certainly reaches {}. {} may, {}: {}.",
            x.name(),
            count_of(m, "test", "tests"),
            why.over(),
            first_of(&maybe, HEADLINE_NAMES)
        ),
        (c, m) => format!(
            "{} is covered by {}: {}.{}",
            x.name(),
            at_least(c, "test", "tests", open || m > 0),
            first_of(&certain, HEADLINE_NAMES),
            if m > 0 {
                format!(" {} reach it, {}.", count_of(m, "more may", "more may"), why.over())
            } else {
                String::new()
            }
        ),
    };
    if !all.is_empty() && !senders.is_empty() {
        headline.push_str(&format!(
            " {} to it through a message{over}; whether the code behind the message runs then is not known.",
            count_of(senders.len(), "more leads", "more lead")
        ));
    }
    if !(all.is_empty() && senders.is_empty()) && !places.is_empty() {
        headline.push_str(&format!(
            " Test code names it in {} without calling it.",
            count_of(places.len(), "more place", "more places")
        ));
    }
    headline.push_str(&run_for_all(&for_all));
    headline.push_str(&send_for_all(&sending_for_all, senders.is_empty()));
    if !through_base.is_empty() {
        headline.push_str(&format!(
            " {} a call of the same method of a base type or an interface, which may run this one.",
            count_of(through_base.len(), "test reaches", "tests reach")
        ));
    }
    headline.push_str(&unknown.sentence(!all.is_empty()));
    if !elsewhere.is_empty() {
        headline.push_str(&format!(
            " {} with this name outside the tests {} no known target{}.",
            count_of(elsewhere.len(), "call", "calls"),
            if elsewhere.len() == 1 { "has" } else { "have" },
            match beyond.len() {
                0 => String::new(),
                n => format!("; {} such a call", count_of(n, "test reaches", "tests reach")),
            }
        ));
    }
    headline.push_str(&may_lead_to(onward.len()));
    if !handed.is_empty() {
        headline.push_str(&format!(
            " {} code that hands it on without calling it.",
            count_of(handed.len(), "test reaches", "tests reach")
        ));
    }
    if x.node.label == Symbol {
        headline.push_str(&a.note_outside_callers(&x.node, open || !all.is_empty())?);
    }
    let mut groups = a.groups("Tests that reach it through calls", rows);
    groups.extend(a.groups("Tests that reach it through a request", far));
    groups.push(a.group(
        "Tests that lead to it through a message; whether the code behind the message runs then is not known",
        Certainty::Maybe,
        sent.into_iter().map(|(_, row)| row).collect(),
    ));
    groups.push(a.group(
        "Tests that reach a call of the same method of a base type or an interface, which may run this one",
        Certainty::Unknown,
        through_base,
    ));
    let title = match is_property(&x.node) {
        true => "Test code that reads it",
        false => "Test code that names it without calling it",
    };
    groups.extend(a.groups(title, named.rows));
    groups.push(a.group("Tests that reach such test code", Certainty::Certain, named.through));
    groups.push(a.group(
        "Tests that reach code which hands it on; whether it runs then is not known",
        Certainty::Maybe,
        handed,
    ));
    groups.extend(unknown.groups.iter().cloned());
    let elsewhere = a.loose_rows(&elsewhere);
    groups.push(a.group(
        "Calls with this name outside the tests, target not known",
        Certainty::Unknown,
        elsewhere,
    ));
    groups.push(a.group("Tests that reach such a call", Certainty::Unknown, beyond));
    let onward = a.loose_rows(&onward);
    groups.push(a.group(MAY_LEAD, Certainty::Unknown, onward));
    a.note_helpers(left_out.len());
    a.note(
        "Set-up code of a test is listed under its own name; the tests that run after it are not linked to it. On the \
         way to a test only calls are followed, not functions that are handed on.",
    );
    a.finish(
        Form::Tests,
        format!("Which tests cover {}", introduced(&x.node)),
        headline,
        groups,
    )
}

/// The tests of a constant. It does not run, so no test calls it: what tells of its value are
/// the tests that a change of it can break, which are those of the code that uses it.
fn tests_of_users(a: &mut Asking, x: &Subject) -> Result<Answer> {
    let (ids, from, bounds) = (x.ids(), Given::From, a.bounds(Rule::Affects));
    let found = ways_within(from, bounds, |bounds| a.derive(Rule::Affects, &ids, from, bounds))?;
    let nodes = facts_nodes(a, &found.facts)?;
    let helpers = helpers_on_the_way(&found.facts, &nodes);
    let mut using: Vec<NodeRec> = Vec::new();
    let mut rows = Vec::new();
    let mut left_out = 0;
    for f in found.facts.iter().filter(|f| !through_data(f)) {
        let Some(user) = nodes.get(&f.to).filter(|n| n.label == Symbol) else {
            continue;
        };
        using.push(user.clone());
        if helpers.contains(f.to.as_str()) {
            left_out += 1;
        } else if user.is_test {
            let text = |steps| {
                format!(
                    "{} reaches it in {steps} steps, through {}",
                    display_name(user),
                    passing(f, &nodes, true)
                )
            };
            rows.push((f.certainty, derived_row(f, user, &nodes, text)));
        }
    }
    nearest_first(&mut rows);
    let mut known: HashSet<String> = using.iter().map(|n| n.id.clone()).collect();
    known.extend(x.ids());
    let onward = a.loose_calls(&using, &known, false)?;
    let onward: Vec<Loose> = onward.into_iter().filter(|l| l.from.is_test).collect();
    let mut headline = verdict(
        &x.name(),
        ("test of code that uses it", "tests of code that uses it"),
        &told(&rows, &nodes, &x.node),
        !onward.is_empty() || a.stopped || found.stopped.is_some(),
        "test of code that uses",
    );
    headline.push_str(&may_lead_to(onward.len()));
    let mut groups = a.groups("Tests of code that uses it", rows);
    let onward = a.loose_rows(&onward);
    groups.push(a.group(MAY_LEAD, Certainty::Unknown, onward));
    a.note_helpers(left_out);
    a.finish(
        Form::Tests,
        format!("Which tests cover {}", introduced(&x.node)),
        headline,
        groups,
    )
}

/// The title of the calls in tests that may lead to a thing.
const MAY_LEAD: &str = "Calls in tests that may lead to it, target not known";

/// How many calls in tests may lead to a thing, as a sentence behind others.
fn may_lead_to(calls: usize) -> String {
    match calls {
        0 => String::new(),
        n => format!(
            " {} in tests may lead to it, with a target that is not known.",
            count_of(n, "call", "calls")
        ),
    }
}

/// The fixtures that reach a thing and run for tests that do not ask for them, as a sentence
/// behind others.
fn run_for_all(fixtures: &[&NodeRec]) -> String {
    match fixtures {
        [] => String::new(),
        [one] => format!(
            " The fixture `{}` reaches it, which pytest runs for every test in `{}` by itself.",
            display_name(one),
            reach_of_fixture(one)
        ),
        more => {
            let names: Vec<String> = more.iter().map(|n| format!("`{}`", display_name(n))).collect();
            format!(
                " {} fixtures reach it that pytest runs by itself for the tests beside them: {}.",
                more.len(),
                first_of(&names, HEADLINE_NAMES)
            )
        }
    }
}

/// The same for those that only lead to it through a message. What that does not say is told
/// where it `is_new`.
fn send_for_all(fixtures: &[&NodeRec], is_new: bool) -> String {
    let said = match fixtures {
        [] => return String::new(),
        [one] => format!(
            " The fixture `{}`, which pytest runs for every test in `{}` by itself, leads to it through a message.",
            display_name(one),
            reach_of_fixture(one)
        ),
        more => {
            let names: Vec<String> = more.iter().map(|n| format!("`{}`", display_name(n))).collect();
            format!(
                " {} fixtures that pytest runs by itself for the tests beside them lead to it through a message: {}.",
                more.len(),
                first_of(&names, HEADLINE_NAMES)
            )
        }
    };
    match is_new {
        true => said + " Whether the code behind the message runs then is not known.",
        false => said,
    }
}

/// Test code that names a thing without calling it.
#[derive(Default)]
struct Named {
    rows: Vec<(Certainty, Row)>,
    /// The tests that call such code.
    through: Vec<Row>,
    nodes: HashMap<String, NodeRec>,
}

impl Asking<'_> {
    /// Which of these are fixtures of pytest: they serve the tests that ask for them.
    pub(super) fn fixtures_among(&self, nodes: &HashMap<String, NodeRec>) -> Result<Vec<FactSite>> {
        let mut ids: Vec<String> = nodes
            .values()
            .filter(|n| n.is_test && n.file_path.ends_with(".py"))
            .map(|n| n.id.clone())
            .collect();
        ids.sort();
        self.store.facts_of(&ids, fact::FIXTURE)
    }

    /// Test code that names the thing without calling it: a test hands a component to what
    /// shows it (`mount(OrderCard)`), or a command to what runs it. Who is in `known` is left
    /// out.
    fn named_in_tests(&mut self, x: &Subject, known: &HashSet<String>) -> Result<Named> {
        if x.node.label != Symbol {
            return Ok(Named::default());
        }
        let mut naming = self.store.edges(&x.ids(), &[EdgeType::References], Direction::In)?;
        naming.retain(|e| Certainty::of(e) == Certainty::Certain && !known.contains(&e.from));
        let nodes = self.nodes(naming.iter().flat_map(|e| [e.from.clone(), e.to.clone()]))?;
        naming.retain(|e| nodes.get(&e.from).is_some_and(|n| n.is_test));
        let mut uses: BTreeMap<String, Step> = BTreeMap::new();
        for e in &naming {
            uses.entry(e.from.clone()).or_insert_with(|| step(e, &nodes));
        }
        let told: HashSet<String> = known.iter().chain(uses.keys()).cloned().collect();
        Ok(Named {
            rows: self.edge_rows(&naming, &nodes, |e| e.from.clone()),
            through: self.reaching(&uses, &told, Certainty::Certain, "which names it")?,
            nodes,
        })
    }

    /// Says how much test code was left out because it only serves other tests.
    pub(super) fn note_helpers(&mut self, n: usize) {
        if n > 0 {
            self.note(format!(
                "{} not listed: test code that other test code calls, which is listed instead.",
                count_of(n, "helper is", "helpers are")
            ));
        }
    }

    /// Tests that reach code which names the function without calling it: it is
    /// handed to something that may call it (a thread pool, a table of
    /// handlers). Tests in `known` are left out.
    fn handed_on(&mut self, x: &Subject, known: &HashSet<String>) -> Result<Vec<Row>> {
        if !matches!(x.node.kind.as_str(), kind::FUNCTION | kind::METHOD) {
            return Ok(Vec::new());
        }
        let naming: Vec<EdgeRec> = self
            .store
            .edges(&x.ids(), &[EdgeType::References], Direction::In)?
            .into_iter()
            .filter(|e| !is_open(&e.method) && !known.contains(&e.from))
            .collect();
        let nodes = self.nodes(naming.iter().flat_map(|e| [e.from.clone(), e.to.clone()]))?;
        let mut uses: BTreeMap<String, Step> = BTreeMap::new();
        for e in &naming {
            if nodes.get(&e.from).is_some_and(|n| !n.is_test && n.kind != kind::MODULE) {
                uses.entry(e.from.clone()).or_insert_with(|| step(e, &nodes));
            }
        }
        self.reaching(&uses, known, Certainty::Maybe, "which hands it on")
    }

    /// Tests that call the same method of a type above, or reach code that does: which one runs
    /// then is not known. Tests in `known` are left out.
    fn tests_through_bases(&mut self, x: &Subject, known: &HashSet<String>) -> Result<Vec<Row>> {
        let (calls, nodes) = self.not_told(calls_of_bases(self.store, &x.parts)?, known)?;
        let is_test = |e: &&EdgeRec| nodes.get(&e.from).is_some_and(|n| n.is_test);
        let (tests, code): (Vec<&EdgeRec>, Vec<&EdgeRec>) = calls.iter().partition(is_test);
        let mut uses: BTreeMap<String, Step> = BTreeMap::new();
        for e in code {
            let as_unknown = Step {
                certainty: Certainty::Unknown,
                ..step(e, &nodes)
            };
            uses.entry(e.from.clone()).or_insert(as_unknown);
        }
        let tests: Vec<EdgeRec> = tests.into_iter().cloned().collect();
        let rows = self.edge_rows(&tests, &nodes, |e| e.from.clone());
        let mut rows: Vec<Row> = rows.into_iter().map(|(_, row)| row).collect();
        let mut told = known.clone();
        told.extend(tests.iter().map(|e| e.from.clone()));
        let how = "which calls that of a base type or an interface";
        rows.extend(self.reaching(&uses, &told, Certainty::Unknown, how)?);
        if !rows.is_empty() {
            self.note_fits(x, (&calls, &nodes))?;
        }
        Ok(rows)
    }

    /// Tests that reach one of `uses` (a piece of code, and the way it may use
    /// the thing asked about), with that use as the last step.
    fn reaching(
        &mut self,
        uses: &BTreeMap<String, Step>,
        known: &HashSet<String>,
        certainty: Certainty,
        what: &str,
    ) -> Result<Vec<Row>> {
        let by: Vec<String> = uses.keys().cloned().collect();
        let found = self.derive(Rule::Covers, &by, Given::To, &self.bounds(Rule::Covers))?;
        let nodes = facts_nodes(self, &found.facts)?;
        let mut rows = Vec::new();
        let mut seen: HashSet<&str> = HashSet::new();
        for f in &found.facts {
            let (Some(test), Some(last)) = (nodes.get(&f.from), uses.get(&f.to)) else {
                continue;
            };
            if !test.is_test || known.contains(&test.id) || !seen.insert(&f.from) {
                continue;
            }
            let mut chain = steps(f, &nodes);
            chain.push(last.clone());
            let by = nodes.get(&f.to).map(display_name).unwrap_or_default();
            rows.push((
                certainty,
                Row {
                    text: format!("{} reaches {by}, {what}", display_name(test)),
                    name: candidate(test).name,
                    path: test.file_path.clone(),
                    line: test.start_line,
                    end_line: test.end_line,
                    via: "may reach".into(),
                    chain,
                    id: test.id.clone(),
                },
            ));
        }
        nearest_first(&mut rows);
        Ok(rows.into_iter().map(|(_, r)| r).collect())
    }
}
