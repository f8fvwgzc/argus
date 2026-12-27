//! Which tests have to run after a change. Much of the test code that a change reaches is no
//! test: a fixture, a helper, a method of a fake. What has to run then are the tests that use it.

use super::{by_name, first_of_these, step_users, strength, weaker, Reached, Walk};
use crate::may_run::{by_id, ids_of_types_around};
use anyhow::Result;
use argus_core::{fact, kind, method, Direction, EdgeRec, EdgeType, NodeLabel, NodeRec};
use argus_store::GraphStore;
use std::cmp::Reverse;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Steps at most from the test code at the ends of a walk to the tests that use it.
const MOST_STEPS: usize = 3;

/// How test code uses a class: it makes an object of it, names it, or extends it.
const USES_OF_A_CLASS: [EdgeType; 3] = [EdgeType::Calls, EdgeType::References, EdgeType::Inherits];

/// The strongest way to a piece of test code: how sure it is, what it uses, and where.
struct Way {
    confidence: f64,
    how: String,
    hops: u8,
    used: String,
    via: EdgeRec,
}

impl Walk {
    /// Goes on from the test code that the walk reached to the tests that use it, until there
    /// are `most` of them. What other test code uses is a helper from then on. A test among the
    /// `starts` can use what was reached from it, a helper that reads the row which it wrote, and
    /// is not one of those that lead to itself.
    pub(crate) fn follow_tests(&mut self, store: &dyn GraphStore, starts: &[String], most: usize) -> Result<()> {
        let of_tests = self.reached.iter().filter(|r| is_test_code(&r.node));
        let mut known: HashMap<String, (f64, String, u8)> = of_tests
            .map(|r| (r.node.id.clone(), (r.confidence, r.method.clone(), r.hops)))
            .collect();
        for e in &self.edges {
            let (user, used) = match e.edge_type.from_depends_on_to() {
                Some(false) => (&e.to, &e.from),
                _ => (&e.from, &e.to),
            };
            if user != used && known.contains_key(user) && known.contains_key(used) {
                self.helpers.insert(used.clone());
            }
        }
        let ends = self
            .reached
            .iter()
            .map(|r| &r.node)
            .filter(|n| known.contains_key(&n.id));
        let mut ends: Vec<NodeRec> = ends.filter(|n| !self.helpers.contains(&n.id)).cloned().collect();
        self.last.retain(|id| !known.contains_key(id));
        for _ in 0..MOST_STEPS {
            if ends.is_empty() {
                break;
            }
            let mut uses = users_of(store, &ends)?;
            uses.retain(|(user, used, e)| user != used && e.method != method::UNRESOLVED);
            let mut found: BTreeMap<String, Way> = BTreeMap::new();
            for (user, used, via) in &uses {
                let (confidence, how, hops) = &known[used];
                let way = Way {
                    confidence: confidence.min(via.confidence),
                    how: weaker(how, &via.method).to_string(),
                    hops: hops.saturating_add(1),
                    used: used.clone(),
                    via: via.clone(),
                };
                let is_better = |old: &Way| (strength(&way.how), way.confidence) > (strength(&old.how), old.confidence);
                if !known.contains_key(user) && found.get(user).is_none_or(is_better) {
                    found.insert(user.clone(), way);
                }
            }
            let ids: Vec<String> = found.keys().cloned().collect();
            let mut new: Vec<NodeRec> = store.nodes(&ids)?.into_iter().filter(is_test_code).collect();
            let ids: HashSet<&str> = new.iter().map(|n| n.id.as_str()).collect();
            let served = uses
                .iter()
                .filter(|(user, ..)| known.contains_key(user) || ids.contains(user.as_str()));
            self.helpers.extend(served.map(|(_, used, _)| used.clone()));
            new.retain(|n| !starts.contains(&n.id));

            let room = most.saturating_sub(known.len() - self.helpers.len());
            let weight = |n: &NodeRec| Reverse(found.get(&n.id).map_or(0, |way| strength(&way.how)));
            let (new, is_cut) = first_of_these(new, room, weight);
            self.cut.0 |= is_cut;
            self.truncated |= is_cut;
            for node in &new {
                let Some(way) = found.remove(&node.id) else { continue };
                known.insert(node.id.clone(), (way.confidence, way.how.clone(), way.hops));
                self.reached.push(Reached {
                    node: node.clone(),
                    hops: way.hops,
                    confidence: way.confidence,
                    method: way.how,
                    via: way.via,
                    parent: way.used,
                });
            }
            ends = new;
        }
        self.last.extend(ends.into_iter().map(|n| n.id));
        self.keep_tests_by_name(store)?;
        self.reached
            .sort_by(|a, b| a.hops.cmp(&b.hops).then_with(|| by_name(&a.node, &b.node)));
        Ok(())
    }

    /// None of the [`tests_by_name`] is a helper: a `main` at the end of the file calls them too.
    fn keep_tests_by_name(&mut self, store: &dyn GraphStore) -> Result<()> {
        let nodes = self.reached.iter().map(|r| &r.node);
        let named = tests_by_name(store, nodes.filter(|n| self.helpers.contains(&n.id)))?;
        self.helpers.retain(|id| !named.contains(id));
        Ok(())
    }

    /// Whether other test code uses this piece of test code. Known after [`Walk::follow_tests`].
    pub(crate) fn is_helper(&self, id: &str) -> bool {
        self.helpers.contains(id)
    }
}

/// The ids of those of `nodes` that pytest runs by themselves, whoever calls them besides: each
/// function that is called `test…` and is no fixture.
pub(crate) fn tests_by_name<'a>(
    store: &dyn GraphStore,
    nodes: impl Iterator<Item = &'a NodeRec>,
) -> Result<HashSet<String>> {
    let named: Vec<&NodeRec> = nodes
        .filter(|n| is_of_pytest(n) && n.name.starts_with("test"))
        .collect();
    let fixtures = fixtures_among(store, named.iter().copied())?;
    let ids = named.into_iter().map(|n| n.id.clone());
    Ok(ids.filter(|id| !fixtures.contains(id)).collect())
}

/// The ids of those of `nodes` that are fixtures of pytest.
pub(crate) fn fixtures_among<'a>(
    store: &dyn GraphStore,
    nodes: impl Iterator<Item = &'a NodeRec>,
) -> Result<HashSet<String>> {
    let ids: Vec<String> = nodes.filter(|n| is_of_pytest(n)).map(|n| n.id.clone()).collect();
    if ids.is_empty() {
        return Ok(HashSet::new());
    }
    let facts = store.facts_of(&ids, fact::FIXTURE)?.into_iter();
    Ok(facts.map(|f| f.symbol_id).collect())
}

/// Whether the name of this piece of test code tells if it is a test. Top-level code has that of
/// its file.
fn is_of_pytest(n: &NodeRec) -> bool {
    n.file_path.ends_with(".py") && n.kind != kind::MODULE
}

/// Whether a test runner of Python looks for tests in this file. What is called `test_order` in
/// `helpers.py` or `conftest.py` runs only where a test calls it.
pub(crate) fn has_tests_by_name(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    let is_named_so = name.starts_with("test_") || name.ends_with("_test.py") || name.ends_with("_tests.py");
    is_named_so || matches!(name, "test.py" | "tests.py")
}

/// Which other test code uses `ends`, pieces of test code, as (user, the id of what it uses, where).
pub(crate) fn uses_by_tests(store: &dyn GraphStore, ends: &[NodeRec]) -> Result<Vec<(NodeRec, String, EdgeRec)>> {
    let mut uses = users_of(store, ends)?;
    uses.retain(|(user, used, e)| user != used && e.method != method::UNRESOLVED);
    let users = by_id(store, uses.iter().map(|(user, ..)| user.clone()))?;
    let of_tests = uses.into_iter().filter_map(|(user, used, e)| {
        let user = users.get(&user).filter(|n| is_test_code(n))?;
        Some((user.clone(), used, e))
    });
    Ok(of_tests.collect())
}

fn is_test_code(n: &NodeRec) -> bool {
    n.is_test && n.label == NodeLabel::Symbol && n.kind != kind::UNRESOLVED
}

/// Who uses `ends`, as (user, what it uses, where). Who makes an object of a class in the
/// tests uses its methods as well: often only the code that is tested calls those of a fake.
/// A method that is a test by its name runs without that.
fn users_of(store: &dyn GraphStore, ends: &[NodeRec]) -> Result<Vec<(String, String, EdgeRec)>> {
    let ids: Vec<String> = ends.iter().map(|n| n.id.clone()).collect();
    let direct = step_users(store, &ids)?.into_iter();
    let direct = direct.map(|(user, e)| {
        let used = if user == e.to { &e.from } else { &e.to };
        (user, used.clone(), e)
    });
    // The constructor of a type runs where the type is made.
    let is_end: HashSet<&str> = ids.iter().map(String::as_str).collect();
    let mut uses: Vec<_> = direct.filter(|(_, used, _)| is_end.contains(used.as_str())).collect();
    let methods = ends
        .iter()
        .filter(|n| n.kind == kind::METHOD && !n.name.starts_with("test"));
    let methods: Vec<&NodeRec> = methods.collect();
    let types = by_id(store, methods.iter().flat_map(|n| ids_of_types_around(n)))?;
    let mut methods_of: BTreeMap<String, Vec<&NodeRec>> = BTreeMap::new();
    for n in methods {
        if let Some(of) = ids_of_types_around(n).find(|id| types.contains_key(id)) {
            methods_of.entry(of).or_default().push(n);
        }
    }
    let types: Vec<String> = methods_of.keys().cloned().collect();
    for e in store.edges(&types, &USES_OF_A_CLASS, Direction::In)? {
        for n in methods_of.get(&e.to).into_iter().flatten() {
            uses.push((e.from.clone(), n.id.clone(), e.clone()));
        }
    }
    Ok(uses)
}

#[cfg(test)]
mod tests {
    use super::has_tests_by_name;

    #[test]
    fn a_runner_looks_for_tests_in_files_of_these_names() {
        let files = [
            "tests/test_order.py",
            "shop/order_test.py",
            "order_tests.py",
            "shop/tests.py",
            "tests/test.py",
        ];
        assert!(files.into_iter().all(has_tests_by_name));
        let others = [
            "tests/helpers.py",
            "tests/conftest.py",
            "tests/testing.py",
            "shop/latest.py",
        ];
        assert!(!others.into_iter().any(has_tests_by_name));
    }
}
