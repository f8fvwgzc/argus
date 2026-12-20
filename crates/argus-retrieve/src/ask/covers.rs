//! Which tests reach a thing.

use super::answers::*;
use super::forms::Form;
use super::links::{is_common, is_open, Loose};
use super::{candidate, count_of, first_of, step, steps, Answer, Asking, Row, Step, Subject};
use crate::names::display_name;
use crate::ontology::{Bounds, Certainty, Given, Rule};
use anyhow::Result;
use argus_core::{kind, Direction, EdgeRec, EdgeType, NodeLabel, NodeRec};
use std::collections::{BTreeMap, HashSet};
use NodeLabel::{ApiEndpoint, DbTable, File, Symbol};

/// More callers without a known target than this say that the name is used for
/// many things; their tests are not looked for.
const MOST_CALLERS: usize = 40;

pub(super) fn tests(a: &mut Asking, x: &Subject) -> Result<Answer> {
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
    let flows = a.derive(Rule::FlowsTo, &flow_from, Given::To, &bounds)?;
    let mut nodes = facts_nodes(a, &covers.facts)?;
    nodes.extend(facts_nodes(a, &flows.facts)?);
    let is_test = |id: &str| nodes.get(id).is_some_and(|n| n.is_test);
    // Test code that only serves other test code is a helper, not a test.
    let helpers: HashSet<&str> = covers
        .facts
        .iter()
        .chain(&flows.facts)
        .filter(|f| is_test(&f.from))
        .flat_map(|f| f.nodes().unwrap_or_default().into_iter().skip(1))
        .filter(|id| is_test(id))
        .collect();
    let left_out: HashSet<&str> = covers
        .facts
        .iter()
        .chain(&flows.facts)
        .map(|f| f.from.as_str())
        .filter(|id| helpers.contains(id))
        .collect();
    let mut rows = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for f in covers
        .facts
        .iter()
        .filter(|f| is_test(&f.from) && !helpers.contains(f.from.as_str()))
    {
        let Some(test) = nodes.get(&f.from) else { continue };
        seen.insert(&f.from);
        rows.push((
            f.certainty,
            derived_row(f, test, &nodes, |steps| {
                format!(
                    "{} reaches it in {steps} steps, through {}",
                    display_name(test),
                    passing(f, &nodes, false)
                )
            }),
        ));
    }
    for id in &direct {
        seen.insert(id);
    }
    let mut far = Vec::new();
    for f in flows
        .facts
        .iter()
        .filter(|f| is_test(&f.from) && !helpers.contains(f.from.as_str()) && !seen.contains(f.from.as_str()))
        .filter(|f| f.premises.iter().any(|p| p.edge_type != EdgeType::Calls))
    {
        let Some(test) = nodes.get(&f.from) else { continue };
        far.push((
            f.certainty,
            derived_row(f, test, &nodes, |steps| {
                format!(
                    "{} reaches it in {steps} steps, through {}",
                    display_name(test),
                    passing(f, &nodes, false)
                )
            }),
        ));
    }
    nearest_first(&mut rows);
    nearest_first(&mut far);
    let mut known: HashSet<String> = covers
        .facts
        .iter()
        .chain(&flows.facts)
        .map(|f| f.from.clone())
        .collect();
    known.extend(ids.iter().cloned());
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
    let fixtures = a.fixtures(
        covers
            .facts
            .iter()
            .chain(&flows.facts)
            .filter_map(|f| nodes.get(&f.from)),
    )?;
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
            };
            (l.from.id.clone(), step)
        })
        .collect();
    let beyond = if calls.len() <= MOST_CALLERS {
        a.reaching(&calls, &known, Certainty::Unknown, "which calls something of this name")?
    } else {
        Vec::new()
    };
    let all: Vec<(Certainty, Row)> = rows.iter().chain(&far).cloned().collect();
    let Told { certain, maybe } = told(&all, &nodes, &x.node);
    let open = unknown.any()
        || !onward.is_empty()
        || !fixtures.is_empty()
        || !handed.is_empty()
        || !elsewhere.is_empty()
        || a.stopped;
    let mut headline = match (certain.len(), maybe.len()) {
        (0, 0) => format!("The graph knows no test that reaches {}.", x.name()),
        (0, m) => format!(
            "The graph knows no test that certainly reaches {}. {} may, over a link that was matched by name only: {}.",
            x.name(),
            count_of(m, "test", "tests"),
            first_of(&maybe, HEADLINE_NAMES)
        ),
        (c, m) => format!(
            "{} is covered by {}: {}.{}",
            x.name(),
            at_least(c, "test", "tests", open || m > 0),
            first_of(&certain, HEADLINE_NAMES),
            if m > 0 {
                format!(
                    " {} reach it, over a link that was matched by name only.",
                    count_of(m, "more may", "more may")
                )
            } else {
                String::new()
            }
        ),
    };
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
    if !onward.is_empty() {
        headline.push_str(&format!(
            " {} in tests may lead to it, with a target that is not known.",
            count_of(onward.len(), "call", "calls")
        ));
    }
    if !fixtures.is_empty() {
        headline.push_str(&format!(
            " {} a fixture that reaches it.",
            count_of(fixtures.len(), "test takes", "tests take")
        ));
    }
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
    groups.extend(a.groups("Tests that reach it through a request or a message", far));
    groups.push(a.group(
        "Tests that take a fixture which reaches it",
        Certainty::Unknown,
        fixtures,
    ));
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
    groups.push(a.group(
        "Calls in tests that may lead to it, target not known",
        Certainty::Unknown,
        onward,
    ));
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

impl Asking<'_> {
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

    /// Python tests that take a fixture from among `reached` as a parameter:
    /// pytest calls the fixture, so no call in the source links the two.
    pub(super) fn fixtures<'n>(&mut self, reached: impl Iterator<Item = &'n NodeRec>) -> Result<Vec<Row>> {
        let mut rows: Vec<Row> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        let mut looked = 0;
        for n in reached {
            if !n.is_test || !n.file_path.ends_with(".py") || n.kind != kind::FUNCTION || n.name.starts_with("test") {
                continue;
            }
            let body = self.store.symbol_body(&n.id)?.unwrap_or_default();
            let head: String = body
                .lines()
                .take_while(|l| !l.trim_start().starts_with("def "))
                .collect();
            if !head.contains("fixture") || !seen.insert(n.id.clone()) {
                continue;
            }
            looked += 1;
            if looked > 8 {
                self.stopped = true;
                break;
            }
            let Some(root) = self.opts.root.clone() else { break };
            // A fixture is seen by the files under its own folder.
            let folder = n.file_path.rsplit_once('/').map_or("", |(d, _)| d);
            let own_file = !n.file_path.ends_with("conftest.py");
            let files: Vec<String> = self
                .files
                .iter()
                .filter(|f| f.ends_with(".py"))
                .filter(|f| {
                    if own_file {
                        **f == n.file_path
                    } else {
                        f.starts_with(folder)
                    }
                })
                .cloned()
                .collect();
            let read = super::source::lines_with(&root, &files, &n.name, self.until);
            if !read.complete {
                self.stopped = true;
            }
            let mut at: (String, Vec<NodeRec>) = Default::default();
            for h in read.hits {
                if at.0 != h.path {
                    at = (h.path.clone(), self.store.symbols_of_file(&h.path)?);
                }
                let taker =
                    at.1.iter()
                        .filter(|s| s.start_line <= h.line && h.line <= s.end_line && s.id != n.id)
                        .filter(|s| matches!(s.kind.as_str(), kind::FUNCTION | kind::METHOD))
                        .min_by_key(|s| s.end_line - s.start_line);
                let Some(t) = taker.filter(|t| t.is_test && takes(&t.signature, &n.name)) else {
                    continue;
                };
                if seen.insert(t.id.clone()) {
                    rows.push(Row {
                        text: format!("{} takes the fixture {}", display_name(t), n.name),
                        name: candidate(t).name,
                        path: t.file_path.clone(),
                        line: t.start_line,
                        end_line: t.end_line,
                        via: "takes the fixture".into(),
                        chain: Vec::new(),
                        id: t.id.clone(),
                    });
                }
            }
        }
        rows.sort_by(|a, b| (&a.path, a.line).cmp(&(&b.path, b.line)));
        Ok(rows)
    }
}

/// True when a Python signature has a parameter of that name.
pub(super) fn takes(signature: &str, name: &str) -> bool {
    let Some((_, parameters)) = signature.split_once('(') else {
        return false;
    };
    parameters
        .split(',')
        .any(|p| p.split([':', '=', ')']).next().unwrap_or("").trim() == name)
}
