//! Who uses a thing, in a few words: `used by 14 files and by tests in 3 files`. That the
//! graph knows no user is no proof that there is none, so it is said like that.

use crate::may_run::{by_id, calls_of_bases, calls_of_constructors};
use crate::names::{display_name, family};
use crate::roles::Role;
use crate::traverse::{open_uses, with_members};
use anyhow::Result;
use argus_core::{kind, method, property, unresolved_id, Direction, EdgeRec, EdgeType, NodeLabel, NodeRec};
use argus_index::role;
use argus_store::GraphStore;
use std::collections::{BTreeMap, BTreeSet};

/// What makes a thing used. A file is also used by the files that import it.
const USES: [EdgeType; 5] = [
    EdgeType::Calls,
    EdgeType::Inherits,
    EdgeType::Implements,
    EdgeType::References,
    EdgeType::Imports,
];
/// Names that are given of more. The others are counted.
const NAMED: usize = 2;

/// The files that use a thing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Users {
    /// Files besides its own, without tests, by a link that the source writes.
    files: BTreeSet<String>,
    /// Something else in its own file uses it by such a link.
    at_home: bool,
    /// Files whose tests use it by such a link.
    tests: BTreeSet<String>,
    /// More files, by the name alone.
    guessed: BTreeSet<String>,
    /// More files, by a call of the same method of a base type, and these methods.
    through: BTreeSet<String>,
    bases: BTreeSet<String>,
    /// The endpoints that it handles and the queues that it consumes.
    handles: BTreeSet<String>,
    consumes: BTreeSet<String>,
    /// It is read like a field, and the graph has no links of those who do.
    is_property: bool,
    /// Calls of its name whose target is not known: each may be one of it.
    open: usize,
    /// The name of the thing and the family of its language. For all things with both the
    /// calls of `open` are the same ones.
    name: String,
    family: &'static str,
}

/// True for a thing of which the number of its users says something: code that is no test.
pub fn can_be_used(n: &NodeRec) -> bool {
    let is_text = matches!(n.kind.as_str(), kind::DOCUMENT | kind::SECTION | kind::UNRESOLVED);
    n.label == NodeLabel::Symbol && !n.is_test && !is_text
}

/// True for a method that is read like a field: `@property` of Python, `get total()` of
/// TypeScript. No link leads to one from who reads it.
pub fn is_property(n: &NodeRec) -> bool {
    n.kind == kind::METHOD && property::is_one(&n.signature)
}

/// Who uses each of `things`. Who uses a method of a class, or something in a file, uses
/// that class or that file, and who makes an object of a class uses its constructor.
pub fn users(store: &dyn GraphStore, things: &[NodeRec]) -> Result<Vec<Users>> {
    let parts = Parts::read(store, things)?;
    let mut users = vec![Users::default(); things.len()];
    let uses = store.edges(&parts.ids(), &USES, Direction::In)?;
    let made = calls_of_constructors(store, things)?;
    let from = by_id(store, uses.iter().chain(&made).map(|e| e.from.clone()))?;
    let is_test = |e: &EdgeRec| from.get(&e.from).is_some_and(is_for_tests);
    for e in &uses {
        for i in parts.entered(&e.from, &e.to) {
            users[i].add(e, is_test(e));
        }
    }
    for e in &made {
        // The class itself is used by those only who name it.
        for i in parts.entered(&e.from, &e.to).filter(|i| things[*i].id == e.to) {
            users[i].add(e, is_test(e));
        }
    }
    for (user, thing) in users.iter_mut().zip(things) {
        user.settle(&thing.file_path);
    }
    // What a framework or an interface calls has no user that a link leads to.
    let is_open: Vec<bool> = users.iter().map(|u| u.files.is_empty()).collect();
    let open = parts.of_any(&is_open);
    let ids: Vec<String> = open.iter().map(|n| n.id.clone()).collect();
    let answers = store.edges(&ids, &[EdgeType::ExposesApi, EdgeType::Consumes], Direction::Out)?;
    let calls = calls_of_bases(store, &open)?;
    let to = answers.iter().chain(calls.iter().map(|(_, call)| call));
    let to = by_id(store, to.map(|e| e.to.clone()))?;
    for (e, node) in answers.iter().filter_map(|e| Some((e, to.get(&e.to)?))) {
        for i in parts.of(&e.from).iter().filter(|i| is_open[**i]) {
            let names = match e.edge_type {
                EdgeType::Consumes => &mut users[*i].consumes,
                _ => &mut users[*i].handles,
            };
            names.insert(format!("`{}`", node.name));
        }
    }
    for (runs, call) in &calls {
        for i in parts.entered(&call.from, runs).filter(|i| is_open[*i]) {
            let base = to.get(&call.to).map(|m| format!("`{}`", display_name(m)));
            users[i].through.insert(call.evidence_file.clone());
            users[i].bases.extend(base);
        }
    }
    for (user, thing) in users.iter_mut().zip(things) {
        user.settle(&thing.file_path);
        user.is_property = is_property(thing);
    }
    let open = open_uses(store, things)?;
    for (i, (user, thing)) in users.iter_mut().zip(things).enumerate() {
        (user.name, user.family) = (thing.name.clone(), family(&thing.file_path));
        let name = unresolved_id(&thing.name);
        let is_own = |e: &EdgeRec| parts.of(&e.from).contains(&i);
        let may_mean = |e: &EdgeRec| e.to == name && family(&e.evidence_file) == user.family;
        let calls = open.iter().filter(|e| e.edge_type == EdgeType::Calls);
        if thing.kind != kind::MODULE {
            user.open = calls.filter(|e| may_mean(e) && !is_own(e)).count();
        }
    }
    Ok(users)
}

/// A test, or what stands in for the real thing in one.
pub(crate) fn is_for_tests(n: &NodeRec) -> bool {
    n.is_test || matches!(role::of_path(&n.file_path), Role::Test | Role::Fixture)
}

/// The things and what belongs to them: each part with the places of its things.
struct Parts(BTreeMap<String, (NodeRec, Vec<usize>)>);

impl Parts {
    fn read(store: &dyn GraphStore, things: &[NodeRec]) -> Result<Parts> {
        let mut parts: BTreeMap<String, (NodeRec, Vec<usize>)> = BTreeMap::new();
        for (i, thing) in things.iter().enumerate() {
            for part in with_members(store, std::slice::from_ref(thing))? {
                parts.entry(part.id.clone()).or_insert((part, Vec::new())).1.push(i);
            }
        }
        Ok(Parts(parts))
    }

    fn ids(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }

    fn of(&self, id: &str) -> &[usize] {
        self.0.get(id).map_or(&[], |(_, things)| things)
    }

    /// The parts of the things that are marked.
    fn of_any(&self, marked: &[bool]) -> Vec<NodeRec> {
        let parts = self.0.values().filter(|(_, things)| things.iter().any(|i| marked[*i]));
        parts.map(|(part, _)| part.clone()).collect()
    }

    /// The things that a link leads into. A function that calls itself has no user by
    /// that, and a class has none by its own methods.
    fn entered(&self, from: &str, to: &str) -> impl Iterator<Item = usize> + '_ {
        let inside = self.of(from);
        self.of(to).iter().copied().filter(|i| !inside.contains(i))
    }
}

impl Users {
    fn add(&mut self, e: &EdgeRec, is_test: bool) {
        let files = match e.method.as_str() {
            method::STATIC if is_test => &mut self.tests,
            method::STATIC => &mut self.files,
            method::INFERRED => &mut self.guessed,
            _ => return,
        };
        files.insert(e.evidence_file.clone());
    }

    /// Its own file is told apart, and no file is counted twice.
    fn settle(&mut self, own: &str) {
        self.at_home |= self.files.remove(own);
        let (files, tests, at_home) = (&self.files, &self.tests, self.at_home);
        let is_known = |f: &String| files.contains(f) || tests.contains(f) || (at_home && f == own);
        self.guessed.retain(|f| !is_known(f));
        self.through.retain(|f| !is_known(f) && !self.guessed.contains(f));
    }

    /// To compare: the thing with more users has the greater one. What only may use it
    /// counts behind all that does.
    pub fn weight(&self) -> (usize, usize, bool, usize, usize) {
        let perhaps = self.guessed.len() + self.through.len();
        (self.files.len(), perhaps, self.at_home, self.tests.len(), self.open)
    }

    /// `used by 14 files and by tests in 3 files`
    pub fn in_short(&self) -> String {
        self.told(false)
    }

    /// `used by 14 files (web/Cart.tsx, web/Home.tsx and 12 more)`
    pub fn with_places(&self) -> String {
        self.told(true)
    }

    /// Who uses each of the things in one list, in a few words, and the lines behind that list.
    /// A thing of which nothing is to be said has no users here.
    ///
    /// The calls of a name whose target is not known are the same ones for all things of that name,
    /// so they are told once, behind the list: "49 calls of `refund` have no known target: each may
    /// be a call of one of these." In two languages they are others, and then each thing has its own.
    pub fn in_a_list(things: &[Option<&Users>]) -> (Vec<String>, Vec<String>) {
        let mut open: BTreeMap<&str, Vec<&Users>> = BTreeMap::new();
        for users in things.iter().flatten().filter(|users| users.open > 0) {
            open.entry(&users.name).or_default().push(users);
        }
        let same = |a: &Users, b: &Users| (a.open, a.family) == (b.open, b.family);
        open.retain(|_, all| all.len() > 1 && all.iter().all(|users| same(users, all[0])));
        let each = |users: &Option<&Users>| match users {
            None => String::new(),
            Some(users) if open.contains_key(users.name.as_str()) => users.known(false),
            Some(users) => users.in_short(),
        };
        let behind = open.iter().map(|(name, all)| {
            let calls = without_target(all[0].open, &format!("`{name}`"));
            let each = if all[0].open == 1 { "it" } else { "each" };
            format!("{calls}: {each} may be a call of one of these.")
        });
        (things.iter().map(each).collect(), behind.collect())
    }

    fn told(&self, places: bool) -> String {
        match self.open {
            0 => self.known(places),
            n => format!("{}; {}", self.known(places), without_target(n, "this name")),
        }
    }

    /// The same without the calls whose target is not known.
    fn known(&self, places: bool) -> String {
        let count = |files: &BTreeSet<String>| {
            let files_or_file = if files.len() == 1 { "file" } else { "files" };
            let named = if places {
                format!(" ({})", first_of(files))
            } else {
                String::new()
            };
            format!("{} {files_or_file}{named}", files.len())
        };
        let mut known = Vec::new();
        if !self.files.is_empty() {
            known.push(format!("by {}", count(&self.files)));
        } else if self.at_home {
            known.push("in its own file".to_string());
        }
        if !self.tests.is_empty() {
            known.push(format!("by tests in {}", count(&self.tests)));
        }
        let mut said = Vec::new();
        for (verb, names) in [("handles", &self.handles), ("consumes", &self.consumes)] {
            if !names.is_empty() {
                said.push(format!("{verb} {}", first_of(names)));
            }
        }
        if !known.is_empty() {
            said.push(format!("used {}", known.join(" and ")));
        }
        let perhaps = if known.is_empty() {
            "perhaps used by"
        } else {
            "perhaps also by"
        };
        if !self.guessed.is_empty() {
            said.push(format!("{perhaps} {}", count(&self.guessed)));
        }
        if !self.through.is_empty() {
            let bases = first_of(&self.bases);
            said.push(format!("{perhaps} {} through {bases}", count(&self.through)));
        }
        match said.is_empty() {
            true if self.is_property => "a property, and the graph does not know who reads it".to_string(),
            true => "the graph knows no user".to_string(),
            false => said.join(", "),
        }
    }
}

/// `49 calls of this name have no known target`
fn without_target(calls: usize, name: &str) -> String {
    match calls {
        1 => format!("1 call of {name} has no known target"),
        n => format!("{n} calls of {name} have no known target"),
    }
}

/// `a, b and 12 more`
fn first_of(names: &BTreeSet<String>) -> String {
    let first: Vec<&str> = names.iter().take(NAMED).map(String::as_str).collect();
    match names.len() - first.len() {
        0 => first.join(", "),
        more => format!("{} and {more} more", first.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(names: &[&str]) -> BTreeSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    #[test]
    fn users_are_told_by_how_sure_they_are() {
        let none = Users::default();
        assert_eq!(none.in_short(), "the graph knows no user");
        let property = Users {
            is_property: true,
            ..Users::default()
        };
        assert_eq!(
            property.in_short(),
            "a property, and the graph does not know who reads it"
        );
        let mut users = Users {
            files: set(&["a.ts", "b.ts", "c.ts"]),
            tests: set(&["a.test.ts"]),
            guessed: set(&["d.ts", "a.ts"]),
            ..Users::default()
        };
        users.settle("own.ts");
        assert_eq!(
            users.in_short(),
            "used by 3 files and by tests in 1 file, perhaps also by 1 file"
        );
        assert_eq!(
            users.with_places(),
            "used by 3 files (a.ts, b.ts and 1 more) and by tests in 1 file (a.test.ts), perhaps also by 1 file (d.ts)"
        );
    }

    #[test]
    fn calls_of_the_name_without_a_known_target_are_told_and_count_last() {
        let nobody = Users::default();
        let one = Users {
            open: 1,
            ..Users::default()
        };
        assert_eq!(
            one.in_short(),
            "the graph knows no user; 1 call of this name has no known target"
        );
        let used = Users {
            at_home: true,
            ..Users::default()
        };
        let both = Users {
            open: 49,
            ..used.clone()
        };
        assert_eq!(
            both.with_places(),
            "used in its own file; 49 calls of this name have no known target"
        );
        assert!(nobody.weight() < one.weight() && one.weight() < used.weight() && used.weight() < both.weight());
    }

    #[test]
    fn what_all_things_of_a_name_share_is_told_once_behind_the_list() {
        let of = |name: &str, family: &'static str, open: usize| Users {
            name: name.to_string(),
            family,
            open,
            ..Users::default()
        };
        let told = |things: &[Option<&Users>]| {
            let (each, behind) = Users::in_a_list(things);
            (each.join(" | "), behind.join(" | "))
        };
        let nobody = "the graph knows no user";
        let (refund, total) = (of("refund", "python", 49), of("total", "python", 49));
        // Of a heading nothing is told, `total` is there once, and a file is not called.
        let file = of("refund", "python", 0);
        let list = [Some(&refund), Some(&total), None, Some(&refund), Some(&file)];
        assert_eq!(
            told(&list),
            (
                format!("{nobody} | {nobody}; 49 calls of this name have no known target |  | {nobody} | {nobody}"),
                "49 calls of `refund` have no known target: each may be a call of one of these.".to_string()
            )
        );
        let one = of("total", "python", 1);
        assert_eq!(
            told(&[Some(&one), Some(&one)]),
            (
                format!("{nobody} | {nobody}"),
                "1 call of `total` has no known target: it may be a call of one of these.".to_string()
            )
        );
        // As many calls in another language are other calls.
        let script = of("total", "script", 1);
        let own = format!("{nobody}; 1 call of this name has no known target");
        assert_eq!(
            told(&[Some(&one), Some(&script)]),
            (format!("{own} | {own}"), String::new())
        );
        assert_eq!(
            told(&[Some(&file), Some(&file)]),
            (format!("{nobody} | {nobody}"), String::new())
        );
        assert_eq!(told(&[]), (String::new(), String::new()));
    }

    #[test]
    fn a_use_in_its_own_file_is_told_apart() {
        let mut users = Users {
            files: set(&["own.ts"]),
            guessed: set(&["own.ts"]),
            ..Users::default()
        };
        users.settle("own.ts");
        assert_eq!(users.with_places(), "used in its own file");
        users.files = set(&["a.ts"]);
        assert_eq!(users.in_short(), "used by 1 file");
    }

    #[test]
    fn what_a_framework_or_an_interface_calls_is_said() {
        let users = Users {
            handles: set(&["`GET /orders`"]),
            ..Users::default()
        };
        assert_eq!(users.in_short(), "handles `GET /orders`");
        let users = Users {
            tests: set(&["a.test.ts"]),
            through: set(&["refunds.ts"]),
            bases: set(&["`Provider.refund`"]),
            ..Users::default()
        };
        assert_eq!(
            users.in_short(),
            "used by tests in 1 file, perhaps also by 1 file through `Provider.refund`"
        );
    }
}
