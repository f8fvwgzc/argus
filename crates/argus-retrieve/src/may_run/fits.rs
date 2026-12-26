//! Interfaces that a class fits without naming them. An object of `class Disk` with the methods
//! `put` and `take` can stand wherever a `class Store(Protocol)` with these two is asked for, and
//! in TypeScript wherever an `interface Store` is. So `store.put(x)` may run `Disk.put`, though
//! nothing in the source leads from the one to the other. In Java, C# and Kotlin a class has to
//! name what it implements: nothing is looked for there.

use super::{by_id, can_be_replaced, ids_of_types_around, last_part, Family, Sites};
use crate::names::family;
use anyhow::Result;
use argus_core::{kind, lang, method, property, split_words, symbol_id, Direction, EdgeRec, EdgeType, NodeRec};
use argus_store::GraphStore;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Methods of the asked names that are looked through.
const MOST_NAMESAKES: usize = 5_000;

/// The languages in which a class can fit an interface without a word about it.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Typing {
    Python,
    Script,
}

impl Typing {
    fn of(n: &NodeRec) -> Option<Typing> {
        match family(&n.file_path) {
            lang::PYTHON => Some(Typing::Python),
            "script" => Some(Typing::Script),
            _ => None,
        }
    }

    /// The kinds that an interface can have in the graph.
    fn interfaces(self) -> &'static [&'static str] {
        match self {
            Typing::Python => &[kind::CLASS],
            Typing::Script => &[kind::INTERFACE, kind::TYPE],
        }
    }

    /// Whether a file of this name stands in the folder of a package.
    fn is_manifest(self, name: &str) -> bool {
        match self {
            Typing::Python => matches!(name, "pyproject.toml" | "setup.py"),
            Typing::Script => name == "package.json",
        }
    }
}

/// `class Store(Protocol)`, `class Store(Sized, Protocol[T])`, `class Store[T](Protocol)`.
fn is_protocol(n: &NodeRec) -> bool {
    let behind = n.signature.split_once(n.name.as_str()).map_or("", |(_, rest)| rest);
    let bases = match behind.strip_prefix('[') {
        Some(parameters) => parameters.split_once("](").map(|(_, bases)| bases),
        None => behind.strip_prefix('('),
    };
    let bases = bases.map_or("", |text| text.rsplit_once(')').map_or(text, |(bases, _)| bases));
    let mut names = bases
        .split(',')
        .map(|base| base.split('[').next().unwrap_or(base).trim());
    names.any(|name| last_part(name) == "Protocol")
}

fn is_interface(n: &NodeRec) -> bool {
    match Typing::of(n) {
        Some(Typing::Python) => is_protocol(n),
        Some(typing) => typing.interfaces().contains(&n.kind.as_str()),
        None => false,
    }
}

/// The ids that the interface can have which a method is written in.
fn ids_of_interface(m: &NodeRec) -> Vec<String> {
    let of = m
        .qualified_name
        .strip_suffix(&m.name)
        .and_then(|of| of.strip_suffix('.'));
    let (Some(typing), Some(of)) = (Typing::of(m), of) else {
        return Vec::new();
    };
    let ids = typing.interfaces().iter().map(|kind| symbol_id(&m.file_path, of, kind));
    ids.collect()
}

/// For each of `methods`, by its id, the methods of the same name in the interfaces that its class
/// fits and does not name. `classes` has the classes of `methods` and the types above them.
pub(super) fn fitted(
    store: &dyn GraphStore,
    methods: &[NodeRec],
    classes: &Family,
) -> Result<BTreeMap<String, Vec<NodeRec>>> {
    let of_classes = methods.iter().filter_map(|m| Some((m, classes.owners.get(&m.id)?)));
    let is_asked = |of: &NodeRec| of.kind == kind::CLASS && Typing::of(of).is_some() && !is_interface(of);
    let asked: Vec<(&NodeRec, &NodeRec)> = of_classes.filter(|(_, of)| is_asked(of)).collect();
    let names: BTreeSet<String> = asked.iter().map(|(m, _)| m.name.clone()).collect();
    if names.is_empty() {
        return Ok(BTreeMap::new());
    }
    let mut named = store.symbols_named(&names.into_iter().collect::<Vec<_>>(), MOST_NAMESAKES)?;
    named.retain(can_be_replaced);
    let types = by_id(store, named.iter().flat_map(ids_of_interface))?;
    named.retain(|m| {
        ids_of_interface(m)
            .iter()
            .any(|id| types.get(id).is_some_and(is_interface))
    });
    if named.is_empty() {
        return Ok(BTreeMap::new());
    }
    let packages = Packages::read(store)?;
    let here: HashSet<_> = asked.iter().map(|(_, class)| packages.of(class)).collect();
    named.retain(|m| here.contains(&packages.of(m)));
    let interfaces = Family::read(store, &named, true)?;
    let types = [classes, &interfaces];
    let types = types
        .into_iter()
        .flat_map(|f| f.owners.values().chain(f.around.values()));
    let written = Written::read(store, types)?;
    let namesakes = Namesakes::read(store, interfaces.owners.values())?;
    let mut fitted: BTreeMap<String, Vec<NodeRec>> = BTreeMap::new();
    for (m, class) in asked {
        let above = classes.types(&class.id);
        let has = written.names(class, classes);
        let fits = named.iter().filter(|other| {
            other.name == m.name
                && interfaces.owners.get(&other.id).is_some_and(|interface| {
                    !above.contains(interface.id.as_str())
                        && packages.of(interface) == packages.of(class)
                        && namesakes.is_meant(interface, class)
                        && fits(&written.methods(interface, &interfaces), &has)
                })
        });
        let fits: Vec<NodeRec> = fits.cloned().collect();
        if !fits.is_empty() {
            fitted.insert(m.id.clone(), fits);
        }
    }
    Ok(fitted)
}

/// Whether a class that has methods of these names can stand for an interface with these methods. One
/// name of one word, such as `run` or `close`, many classes have that nobody hands over there.
fn fits(interface: &[&NodeRec], has: &BTreeSet<&str>) -> bool {
    // A property can be a plain value of the object, and `close?(): void` can be missing.
    let is_needed = |m: &NodeRec| !property::is_one(&m.signature) && !m.signature.contains(&format!("{}?", m.name));
    let (common, missing): (Vec<&NodeRec>, Vec<&NodeRec>) =
        interface.iter().partition(|m| has.contains(m.name.as_str()));
    let common: BTreeSet<&str> = common.iter().map(|m| m.name.as_str()).collect();
    let says_enough = common.len() > 1 || common.iter().any(|name| split_words(name).len() > 1);
    says_enough && !missing.into_iter().any(is_needed)
}

/// Interfaces that share their name with another one: a file that names one of them does not mean
/// the others.
struct Namesakes {
    /// Their ids, by the name.
    ids: HashMap<String, BTreeSet<String>>,
    /// Each id with a file that names it.
    named_in: HashSet<(String, String)>,
}

impl Namesakes {
    fn read<'t>(store: &dyn GraphStore, interfaces: impl Iterator<Item = &'t NodeRec>) -> Result<Namesakes> {
        let mut ids: HashMap<String, BTreeSet<String>> = HashMap::new();
        let mut named_in = HashSet::new();
        for of in interfaces {
            ids.entry(of.name.clone()).or_default().insert(of.id.clone());
            named_in.insert((of.id.clone(), of.file_path.clone()));
        }
        ids.retain(|_, ids| ids.len() > 1);
        let all: Vec<String> = ids.values().flatten().cloned().collect();
        let naming = [EdgeType::References, EdgeType::Inherits, EdgeType::Implements];
        let naming = store.edges(&all, &naming, Direction::In)?.into_iter();
        named_in.extend(naming.map(|e| (e.to, e.evidence_file)));
        Ok(Namesakes { ids, named_in })
    }

    fn is_meant(&self, interface: &NodeRec, class: &NodeRec) -> bool {
        let is_named = |id: &String| self.named_in.contains(&(id.clone(), class.file_path.clone()));
        let of_the_name = self.ids.get(&interface.name).into_iter().flatten();
        is_named(&interface.id) || !of_the_name.into_iter().any(is_named)
    }
}

/// The methods that are written in each of some types, by the id of the type.
struct Written(HashMap<String, Vec<NodeRec>>);

impl Written {
    fn read<'t>(store: &dyn GraphStore, types: impl Iterator<Item = &'t NodeRec>) -> Result<Written> {
        let types: BTreeMap<&str, &NodeRec> = types.map(|t| (t.id.as_str(), t)).collect();
        let mut files: HashMap<&str, Vec<NodeRec>> = HashMap::new();
        let mut written = HashMap::new();
        for (id, t) in types {
            if !files.contains_key(t.file_path.as_str()) {
                let mut methods = store.symbols_of_file(&t.file_path)?;
                methods.retain(can_be_replaced);
                files.insert(&t.file_path, methods);
            }
            let inside = format!("{}.", t.qualified_name);
            let own = files[t.file_path.as_str()].iter();
            let own = own.filter(|m| m.qualified_name.strip_prefix(&inside) == Some(m.name.as_str()));
            written.insert(id.to_string(), own.cloned().collect());
        }
        Ok(Written(written))
    }

    /// The methods of a type and of those above it.
    fn methods(&self, of: &NodeRec, family: &Family) -> Vec<&NodeRec> {
        let types = std::iter::once(of.id.as_str()).chain(family.types(&of.id));
        types.filter_map(|id| self.0.get(id)).flatten().collect()
    }

    fn names(&self, of: &NodeRec, family: &Family) -> BTreeSet<&str> {
        self.methods(of, family).into_iter().map(|m| m.name.as_str()).collect()
    }
}

/// The folders of the packages of each language, by what stands in them. Two packages can have an
/// interface and a class that are alike and never meet.
struct Packages(HashSet<(Typing, String)>);

impl Packages {
    fn read(store: &dyn GraphStore) -> Result<Packages> {
        let mut folders = HashSet::new();
        for path in store.file_hashes()?.into_keys() {
            let (folder, name) = path.rsplit_once('/').unwrap_or(("", &path));
            let typings = [Typing::Python, Typing::Script].into_iter();
            let typings = typings.filter(|typing| typing.is_manifest(name));
            folders.extend(typings.map(|typing| (typing, folder.to_string())));
        }
        Ok(Packages(folders))
    }

    /// The package that something is in, by its folder: "" for the repository.
    fn of<'n>(&self, n: &'n NodeRec) -> Option<(Typing, &'n str)> {
        let typing = Typing::of(n)?;
        let above = |path: &'n str| path.rsplit_once('/').map(|(folder, _)| folder);
        let mut folders = std::iter::successors(above(&n.file_path), |folder| above(folder));
        let folder = folders.find(|folder| self.0.contains(&(typing, folder.to_string())));
        Some((typing, folder.unwrap_or_default()))
    }
}

/// The certain calls of the methods of interfaces that [`fitted`] gave, each with the id of the method
/// of a class that it may run. Those in tests are left out: a test makes the object that it calls, and
/// so it is one of a few.
pub(super) fn calls(store: &dyn GraphStore, fitted: &BTreeMap<String, Vec<NodeRec>>) -> Result<Vec<(String, EdgeRec)>> {
    let named: BTreeMap<&str, &NodeRec> = fitted.values().flatten().map(|m| (m.id.as_str(), m)).collect();
    if named.is_empty() {
        return Ok(Vec::new());
    }
    let ids: Vec<String> = named.keys().map(|id| id.to_string()).collect();
    let mut calls = store.edges(&ids, &[EdgeType::Calls], Direction::In)?;
    calls.retain(|e| e.method == method::STATIC);
    let callers = by_id(store, calls.iter().map(|e| e.from.clone()))?;
    let methods: Vec<NodeRec> = named.values().map(|m| (*m).clone()).collect();
    let interfaces = Family::read(store, &methods, false)?;
    // What a call is made on makes a difference only where a type names the interface.
    let is_named = |call: &&EdgeRec| {
        let owner = interfaces.owners.get(&call.to);
        owner.is_some_and(|of| interfaces.next.contains_key(&of.id))
    };
    let looked_at: BTreeSet<&String> = calls.iter().filter(is_named).map(|call| &call.from).collect();
    let sites = Sites::read(store, looked_at.into_iter())?;
    calls.retain(|call| {
        let (Some(owner), Some(caller)) = (interfaces.owners.get(&call.to), callers.get(&call.from)) else {
            return false;
        };
        // An object of a type that names the interface is none of a class that does not, and
        // `self` in a method of the interface is an object of such a type.
        if caller.is_test || ids_of_types_around(caller).any(|id| id == owner.id) {
            return false;
        }
        let objects = sites.objects(call, named[call.to.as_str()], owner, Some(caller), &interfaces);
        objects.iter().any(|object| object.of == owner.id)
    });
    let mut found = Vec::new();
    for (runs, interfaces) in fitted {
        // A method that passes the call on, as a cache does to the store behind it, means another one.
        let of_these = calls.iter().filter(|call| call.from != *runs);
        let of_these = of_these.filter(|call| interfaces.iter().any(|m| m.id == call.to));
        found.extend(of_these.map(|call| (runs.clone(), call.clone())));
    }
    Ok(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use argus_core::NodeLabel;

    #[test]
    fn a_protocol_is_told_by_its_bases() {
        let is_one = |name: &str, signature: &str| {
            let mut class = NodeRec::bare("1", NodeLabel::Symbol, name, name, kind::CLASS);
            class.signature = signature.to_string();
            is_protocol(&class)
        };
        for signature in [
            "class Store(Protocol)",
            "class Store(typing.Protocol)",
            "class Store(Sized, Protocol[K, V])",
            "class Store[T](Protocol)",
        ] {
            assert!(is_one("Store", signature), "{signature}");
        }
        for signature in [
            "class Store",
            "class Store(Disk)",
            "class Store(Base[Protocol])",
            "class Store(ProtocolBase)",
            "class Store[Protocol]",
            "class Store: # it fits the Protocol (Sink)",
        ] {
            assert!(!is_one("Store", signature), "{signature}");
        }
    }

    #[test]
    fn a_class_fits_when_it_has_what_is_needed_and_that_says_enough() {
        let method = |name: &str, signature: &str| {
            let mut m = NodeRec::bare(name, NodeLabel::Symbol, name, name, kind::METHOD);
            m.signature = signature.to_string();
            m
        };
        let (put, take) = (method("put", "put(x: string): void"), method("take", "take(): string"));
        let close = method("close", "close?(): void");
        let size = method("size", "@property def size(self) -> int");
        let record = method("record_event", "def record_event(self, event)");
        for (interface, has, wanted) in [
            (vec![&put, &take], vec!["put", "take", "other"], true),
            (vec![&put, &take], vec!["put", "other"], false),
            (vec![&put, &take, &close, &size], vec!["put", "take"], true),
            (vec![&put, &close], vec!["put"], false),
            (vec![&put, &close], vec!["put", "close"], true),
            (vec![&put], vec!["put"], false),
            (vec![&record], vec!["record_event"], true),
            (vec![], vec!["put"], false),
        ] {
            let names: Vec<&str> = interface.iter().map(|m| m.name.as_str()).collect();
            assert_eq!(
                fits(&interface, &has.iter().copied().collect()),
                wanted,
                "{names:?} {has:?}"
            );
        }
    }
}
