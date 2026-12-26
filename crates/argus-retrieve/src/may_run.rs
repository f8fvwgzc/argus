//! What a call of a method may run in place of the method it names. `provider.refund()`
//! is written for `PaymentProvider.refund` and runs `StripeProvider.refund`. The source
//! does not say which one, so no edge of the graph does either: it is worked out here
//! when somebody asks, from what extends and implements what, and is said as "may run".

mod fits;

use crate::ontology::relation;
use anyhow::Result;
use argus_core::{fact, kind, lang, method, symbol_id, CallSite, Direction, EdgeRec, EdgeType, NodeLabel, NodeRec};
use argus_index::lang_of;
use argus_store::GraphStore;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// The mark of a step that is such a call, where an edge has how it was found.
pub(crate) const MAY_RUN: &str = "may run";

/// How a guess is linked that goes over the type of an object: the call names the method of a
/// base type or an interface, and this is the method of the only class below that has it.
/// [`tell_bases`] marks it with this, where an edge has how it was found.
pub(crate) const BY_BASE: &str = "calls through a base type";

/// How far types are followed above or below one.
const LEVELS: usize = 6;
/// Calls that are read for one question, to see what they are made on.
const MOST_SITES: usize = 20_000;
/// The kinds of a symbol that can have methods. A constant can hold an object that is written
/// for an interface: `const card: Provider = { refund() { … } }`.
const TYPES: [&str; 5] = [kind::CLASS, kind::INTERFACE, kind::TYPE, kind::ENUM, kind::CONSTANT];

/// Calls of one method that may run the same others.
#[derive(Debug, Clone, Serialize)]
pub struct Fork {
    /// The method that the calls name.
    pub named: NodeRec,
    /// The methods of the same name in the types that extend or implement its type.
    pub runs: Vec<NodeRec>,
    #[serde(skip)]
    pub(crate) calls: Vec<EdgeRec>,
}

/// Who calls the same method of a type above, and so may run a method.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ThroughBases {
    /// The methods that the calls name.
    pub bases: Vec<NodeRec>,
    /// Each caller once, with its first call, in the order of the places.
    pub callers: Vec<(EdgeRec, NodeRec)>,
}

impl Fork {
    /// The method of a base type with those of the types below it, as if it was called.
    pub(crate) fn at(named: &NodeRec, runs: Vec<NodeRec>) -> Fork {
        Fork {
            named: named.clone(),
            runs,
            calls: Vec::new(),
        }
    }

    /// What one of its calls may run. A method that passes the call on, as a cache does
    /// to the store behind it, means another one than itself.
    pub(crate) fn choices(&self, call: &EdgeRec) -> Vec<&NodeRec> {
        self.runs.iter().filter(|m| m.id != call.from).collect()
    }

    /// The same without the methods that only tests have, unless a test calls: what a fake
    /// stands in for is not known.
    pub(crate) fn without_fakes(mut self) -> Fork {
        let of_a_test = self.named.is_test;
        self.runs.retain(|m| of_a_test || !m.is_test);
        self
    }
}

impl ThroughBases {
    pub(crate) fn of(store: &dyn GraphStore, mut calls: Vec<EdgeRec>) -> Result<ThroughBases> {
        calls.sort_by(|a, b| (&a.evidence_file, a.start_line, &a.to).cmp(&(&b.evidence_file, b.start_line, &b.to)));
        let nodes = by_id(store, calls.iter().flat_map(|e| [e.from.clone(), e.to.clone()]))?;
        let named: BTreeSet<&str> = calls.iter().map(|e| e.to.as_str()).collect();
        let mut bases: Vec<NodeRec> = named.iter().filter_map(|id| nodes.get(*id).cloned()).collect();
        bases.sort_by(by_name);
        let mut told = BTreeSet::new();
        let mut callers = Vec::new();
        for call in calls {
            if let Some(caller) = nodes.get(&call.from).filter(|n| told.insert(n.id.clone())) {
                callers.push((call, caller.clone()));
            }
        }
        Ok(ThroughBases { bases, callers })
    }
}

/// For each of `methods`, by its id, the methods of the same name in the types that its
/// own type extends or implements (`up`), or in those that extend or implement it.
pub(crate) fn same_methods(
    store: &dyn GraphStore,
    methods: &[NodeRec],
    up: bool,
) -> Result<BTreeMap<String, Vec<NodeRec>>> {
    Ok(Family::read(store, methods, up)?.same_as(methods))
}

/// Those of `calls` that may run other methods than the one they name, with these.
pub(crate) fn forks(store: &dyn GraphStore, calls: &[EdgeRec]) -> Result<Vec<Fork>> {
    let calls: Vec<&EdgeRec> = calls.iter().filter(|e| is_known_call(e)).collect();
    let named = by_id(store, calls.iter().map(|e| e.to.clone()))?;
    let methods: Vec<NodeRec> = named.into_values().collect();
    let family = Family::read(store, &methods, false)?;
    // Most methods stand once. What a call is made on is read for the others only.
    let mut again: HashMap<&str, (&NodeRec, &NodeRec)> = HashMap::new();
    for m in &methods {
        if let Some(owner) = family.owners.get(&m.id) {
            if !family.same(&m.name, &owner.id).is_empty() {
                again.insert(&m.id, (m, owner));
            }
        }
    }
    let calls: Vec<&EdgeRec> = calls
        .into_iter()
        .filter(|e| again.contains_key(e.to.as_str()))
        .collect();
    let callers = by_id(store, calls.iter().map(|e| e.from.clone()))?;
    let sites = Sites::read(store, callers.keys())?;
    let mut forks: BTreeMap<(&str, Object), Fork> = BTreeMap::new();
    for call in calls {
        let (named, owner) = again[call.to.as_str()];
        for object in sites.objects(call, named, owner, callers.get(&call.from), &family) {
            let fork = forks.entry((&named.id, object)).or_insert_with(|| Fork {
                named: named.clone(),
                runs: family.run_on(object, named),
                calls: Vec::new(),
            });
            fork.calls.push(call.clone());
        }
    }
    let mut forks: Vec<Fork> = forks.into_values().filter(|f| !f.runs.is_empty()).collect();
    forks.sort_by(|a, b| by_name(&a.named, &b.named));
    Ok(forks)
}

/// The calls that name the same method of a type above one of `methods`, or of an interface that
/// its class fits without naming it, and so may run it, each with the id of that one.
pub(crate) fn calls_of_bases(store: &dyn GraphStore, methods: &[NodeRec]) -> Result<Vec<(String, EdgeRec)>> {
    let family = Family::read(store, methods, true)?;
    let mut out = fits::calls(store, &fits::fitted(store, methods, &family)?)?;
    let bases = family.same_as(methods).into_values().flatten();
    let bases: BTreeSet<String> = bases.map(|m| m.id).collect();
    if bases.is_empty() {
        return Ok(out);
    }
    let bases: Vec<String> = bases.into_iter().collect();
    let calls = store.edges(&bases, &[EdgeType::Calls], Direction::In)?;
    let asked: BTreeSet<&str> = methods.iter().map(|m| m.id.as_str()).collect();
    for fork in forks(store, &calls)? {
        for call in &fork.calls {
            let choices = fork.choices(call).into_iter().filter(|m| asked.contains(m.id.as_str()));
            out.extend(choices.map(|m| (m.id.clone(), call.clone())));
        }
    }
    Ok(out)
}

/// The calls that make an object and so run one of `methods` that is a constructor:
/// `Cart(items)` names the class. Each is given as a call of the constructor. A class
/// below that has none of its own runs the one above, where the source leaves no doubt.
pub(crate) fn calls_of_constructors(store: &dyn GraphStore, methods: &[NodeRec]) -> Result<Vec<EdgeRec>> {
    let constructors: Vec<&NodeRec> = methods.iter().filter(|m| is_constructor(m)).collect();
    if constructors.is_empty() {
        return Ok(Vec::new());
    }
    let own_type = |m: &NodeRec| ids_of_types_around(m).take(TYPES.len()).collect::<Vec<_>>();
    let found = by_id(store, constructors.iter().flat_map(|m| own_type(m)))?;
    // The constructors that run for an object of a class, by the id of the class.
    let mut runs: BTreeMap<String, Vec<&NodeRec>> = BTreeMap::new();
    for m in &constructors {
        if let Some(owner) = own_type(m).into_iter().find(|id| found.contains_key(id)) {
            runs.entry(owner).or_default().push(m);
        }
    }
    let mut frontier: Vec<String> = runs.keys().cloned().collect();
    for level in 0..LEVELS {
        if frontier.is_empty() {
            break;
        }
        let mut edges = store.edges(&frontier, &[EdgeType::Inherits], Direction::In)?;
        edges.retain(|e| e.method == method::STATIC && !runs.contains_key(&e.from));
        let types = by_id(store, edges.iter().flat_map(|e| [e.from.clone(), e.to.clone()]))?;
        let its_own = |of: &NodeRec, m: &NodeRec| {
            let name = if is_called_like_its_type(m) { &of.name } else { &m.name };
            id_of_method(of, name)
        };
        let pairs = edges
            .iter()
            .filter_map(|e| Some((types.get(&e.from)?, types.get(&e.to)?, runs.get(&e.to)?)));
        let pairs: Vec<(&NodeRec, &NodeRec, &NodeRec)> = pairs
            .flat_map(|(of, above, run)| run.iter().map(move |m| (of, above, *m)))
            .collect();
        let own = by_id(store, pairs.iter().map(|(of, _, m)| its_own(of, m)))?;
        frontier.clear();
        for (of, above, m) in pairs {
            if !own.contains_key(&its_own(of, m)) && takes_constructor_of(store, of, above, level == 0)? {
                frontier.push(of.id.clone());
                runs.entry(of.id.clone()).or_default().push(m);
            }
        }
    }
    let classes: Vec<String> = runs.keys().cloned().collect();
    let calls = store.edges(&classes, &[EdgeType::Calls], Direction::In)?;
    let calls = calls.iter().filter(|e| is_known_call(e));
    let as_calls_of = |e: &EdgeRec, m: &NodeRec| EdgeRec {
        to: m.id.clone(),
        ..e.clone()
    };
    Ok(calls
        .flat_map(|e| runs[&e.to].iter().map(move |m| as_calls_of(e, m)))
        .collect())
}

/// True when an object of `of`, a class without a constructor of its own, surely runs the one
/// of `above`, which it extends. In Python the first base comes first, and what that has only
/// from a class above it (not `is_own`) another base can replace. A decorator such as
/// `@dataclass` writes one.
fn takes_constructor_of(store: &dyn GraphStore, of: &NodeRec, above: &NodeRec, is_own: bool) -> Result<bool> {
    if !of.file_path.ends_with(".py") {
        return Ok(true);
    }
    let mut bases = of
        .signature
        .split(['(', ')'])
        .nth(1)
        .unwrap_or_default()
        .split([',', '[']);
    let first = bases.next().unwrap_or_default().trim();
    let is_first = first.rsplit('.').next() == Some(&above.name) && (is_own || bases.next().is_none());
    Ok(is_first && !store.symbol_body(&of.id)?.is_some_and(|body| body.starts_with('@')))
}

/// Marks the guesses among `links` that rest on a base type, so that an answer can say it. At
/// the place of the call the graph has the link to the method that it names as well.
pub(crate) fn tell_bases<'e>(store: &dyn GraphStore, links: impl Iterator<Item = &'e mut EdgeRec>) -> Result<()> {
    let mut guesses: Vec<&mut EdgeRec> = links.filter(|e| is_guessed_call(e)).collect();
    if guesses.is_empty() {
        return Ok(());
    }
    let called = by_id(store, guesses.iter().map(|e| e.to.clone()))?;
    let methods: Vec<NodeRec> = called.into_values().filter(can_be_replaced).collect();
    let bases = match methods.is_empty() {
        true => return Ok(()),
        false => same_methods(store, &methods, true)?,
    };
    guesses.retain(|e| bases.contains_key(&e.to));
    let callers: BTreeSet<String> = guesses.iter().map(|e| e.from.clone()).collect();
    if callers.is_empty() {
        return Ok(());
    }
    let callers: Vec<String> = callers.into_iter().collect();
    let place = |e: &EdgeRec, to: &str| (e.from.clone(), e.evidence_file.clone(), e.start_line, to.to_string());
    let calls = store.edges(&callers, &[EdgeType::Calls], Direction::Out)?;
    let named: HashSet<_> = calls
        .iter()
        .filter(|e| is_known_call(e))
        .map(|e| place(e, &e.to))
        .collect();
    for guess in guesses {
        if bases[&guess.to].iter().any(|m| named.contains(&place(guess, &m.id))) {
            guess.method = BY_BASE.to_string();
        }
    }
    Ok(())
}

/// The same with what [`calls_of_bases`] gave for the ends of `links`.
pub(crate) fn tell_these_bases(links: &mut [EdgeRec], of_bases: &[(String, EdgeRec)]) {
    let place = |e: &EdgeRec, runs: &str| (e.from.clone(), e.evidence_file.clone(), e.start_line, runs.to_string());
    let known: HashSet<_> = of_bases.iter().map(|(runs, call)| place(call, runs)).collect();
    for link in links.iter_mut().filter(|e| is_guessed_call(e)) {
        if known.contains(&place(link, &link.to)) {
            link.method = BY_BASE.to_string();
        }
    }
}

fn is_guessed_call(e: &EdgeRec) -> bool {
    e.edge_type == EdgeType::Calls && e.method == method::INFERRED
}

/// The step from the caller of `call` to a method that it may run, at the place of the call.
pub(crate) fn step(call: &EdgeRec, runs: &str) -> EdgeRec {
    EdgeRec {
        to: runs.to_string(),
        method: MAY_RUN.to_string(),
        ..call.clone()
    }
}

/// The step from the method that a call names to one that it may run, at the place where
/// that is written.
pub(crate) fn may_run(named: &str, runs: &NodeRec) -> EdgeRec {
    EdgeRec {
        from: named.to_string(),
        to: runs.id.clone(),
        edge_type: EdgeType::Calls,
        confidence: 1.0,
        method: MAY_RUN.to_string(),
        evidence_file: runs.file_path.clone(),
        start_line: runs.start_line,
        end_line: runs.end_line,
    }
}

/// What the first end of a link does to the second: `calls`, or `may run` for a step.
pub(crate) fn verb(e: &EdgeRec) -> &'static str {
    match e.method.as_str() {
        MAY_RUN => MAY_RUN,
        _ => relation(e.edge_type).verb,
    }
}

fn is_known_call(e: &EdgeRec) -> bool {
    e.edge_type == EdgeType::Calls && matches!(e.method.as_str(), method::STATIC | method::INFERRED)
}

fn by_name(a: &NodeRec, b: &NodeRec) -> std::cmp::Ordering {
    (&a.qualified_name, &a.id).cmp(&(&b.qualified_name, &b.id))
}

/// The nodes with these ids, each once.
pub(crate) fn by_id(store: &dyn GraphStore, ids: impl Iterator<Item = String>) -> Result<BTreeMap<String, NodeRec>> {
    let ids: Vec<String> = ids.collect::<BTreeSet<_>>().into_iter().collect();
    Ok(store.nodes(&ids)?.into_iter().map(|n| (n.id.clone(), n)).collect())
}

/// True for the method that runs when an object of a class is made.
pub fn is_constructor(n: &NodeRec) -> bool {
    let is_named_so = match n.name.as_str() {
        "__init__" | "__new__" | "__construct" | "constructor" => true,
        "init" => n.file_path.ends_with(".swift"),
        "initialize" => n.file_path.ends_with(".rb"),
        _ => is_called_like_its_type(n),
    };
    n.label == NodeLabel::Symbol && n.kind == kind::METHOD && is_named_so
}

/// `Cart.Cart`, as Java, C#, C++ and Dart name a constructor.
fn is_called_like_its_type(n: &NodeRec) -> bool {
    let of = n
        .qualified_name
        .strip_suffix(&n.name)
        .and_then(|rest| rest.strip_suffix('.'));
    of.and_then(|of| of.rsplit('.').next()) == Some(&n.name)
}

/// True for a method that a type below can have in its place, and for a function that can be
/// the one of an object. A constructor is none: it makes an object of its own type, whatever
/// else is called like it.
fn can_be_replaced(n: &NodeRec) -> bool {
    let can_be = match n.kind.as_str() {
        kind::METHOD => !is_constructor(n),
        kind::FUNCTION => lang_of(&n.file_path).is_some_and(lang::is_script),
        _ => false,
    };
    n.label == NodeLabel::Symbol && can_be
}

/// The ids that the types can have which a symbol is written in, the innermost first. An
/// id is made of the file, the full name and the kind.
pub(crate) fn ids_of_types_around(n: &NodeRec) -> impl Iterator<Item = String> + '_ {
    let ends = n.qualified_name.rmatch_indices('.').map(|(at, _)| at);
    ends.flat_map(|end| TYPES.map(|kind| symbol_id(&n.file_path, &n.qualified_name[..end], kind)))
}

/// The one of `types` that a symbol is written in.
fn written_in<'a>(n: &NodeRec, types: &BTreeSet<&'a str>) -> Option<&'a str> {
    ids_of_types_around(n).find_map(|id| types.get(id.as_str()).copied())
}

/// The id of the method that a type has under this name, if it has one, or of the function of
/// an object.
fn id_of_method(of: &NodeRec, name: &str) -> String {
    let kind = match of.kind.as_str() {
        kind::CONSTANT => kind::FUNCTION,
        _ => kind::METHOD,
    };
    symbol_id(&of.file_path, &format!("{}.{name}", of.qualified_name), kind)
}

/// Methods, their types, and the methods of the same name above or below them.
struct Family {
    /// The type of each method, by the id of the method.
    owners: BTreeMap<String, NodeRec>,
    /// What a type extends and implements, or what extends and implements it.
    next: HashMap<String, BTreeSet<String>>,
    /// The types around the owners, and their methods of the same names.
    around: BTreeMap<String, NodeRec>,
    methods: BTreeMap<String, NodeRec>,
}

impl Family {
    fn read(store: &dyn GraphStore, methods: &[NodeRec], up: bool) -> Result<Family> {
        let methods: Vec<&NodeRec> = methods.iter().filter(|m| can_be_replaced(m)).collect();
        let own_type = |m: &NodeRec| ids_of_types_around(m).take(TYPES.len()).collect::<Vec<_>>();
        let found = by_id(store, methods.iter().flat_map(|m| own_type(m)))?;
        let mut owners = BTreeMap::new();
        for m in &methods {
            if let Some(owner) = own_type(m).iter().find_map(|id| found.get(id)) {
                owners.insert(m.id.clone(), owner.clone());
            }
        }
        let next = related_types(store, owners.values().map(|t| t.id.clone()).collect(), up)?;
        let mut family = Family {
            around: by_id(store, next.values().flatten().cloned())?,
            methods: BTreeMap::new(),
            owners,
            next,
        };
        let mut wanted = BTreeSet::new();
        for m in methods {
            if let Some(owner) = family.owners.get(&m.id) {
                wanted.extend(family.ids_of_same(&m.name, &owner.id));
            }
        }
        family.methods = by_id(store, wanted.into_iter())?;
        Ok(family)
    }

    /// Every type above (or below) the one with this id, itself left out.
    fn types(&self, of: &str) -> BTreeSet<&str> {
        let mut found: BTreeSet<&str> = BTreeSet::new();
        let mut todo = vec![of];
        while let Some(at) = todo.pop() {
            for next in self.next.get(at).into_iter().flatten() {
                if next != of && found.insert(next) {
                    todo.push(next);
                }
            }
        }
        found
    }

    fn ids_of_same(&self, name: &str, of: &str) -> BTreeSet<String> {
        let types = self.types(of).into_iter().filter_map(|id| self.around.get(id));
        types.map(|t| id_of_method(t, name)).collect()
    }

    /// The methods called `name` of the types above (or below) this one.
    fn same(&self, name: &str, of: &str) -> Vec<NodeRec> {
        let ids = self.ids_of_same(name, of);
        let mut same: Vec<NodeRec> = ids.iter().filter_map(|id| self.methods.get(id).cloned()).collect();
        same.sort_by(by_name);
        same
    }

    /// [`Family::same`] for each of these methods, by its id.
    fn same_as(&self, methods: &[NodeRec]) -> BTreeMap<String, Vec<NodeRec>> {
        let same = methods.iter().filter_map(|m| {
            let same = self.same(&m.name, &self.owners.get(&m.id)?.id);
            (!same.is_empty()).then(|| (m.id.clone(), same))
        });
        same.collect()
    }

    /// What a call of `named` can run on this object, that method left out.
    fn run_on(&self, object: Object, named: &NodeRec) -> Vec<NodeRec> {
        let of = self.around.get(object.of);
        let own = of.and_then(|of| self.methods.get(&id_of_method(of, &named.name)).cloned());
        let mut runs: Vec<NodeRec> = own.into_iter().collect();
        if !object.made {
            runs.extend(self.same(&named.name, object.of));
        }
        runs.sort_by(by_name);
        runs
    }

    /// The one type of this name among those below another.
    fn below(&self, of: &str, name: &str) -> Option<&NodeRec> {
        let below = self.types(of).into_iter().filter_map(|id| self.around.get(id));
        let mut called_so = below.filter(|t| t.name == name);
        called_so.next().filter(|_| called_so.next().is_none())
    }
}

/// What each type extends and implements (`up`), or what extends and implements it, from
/// these types on.
fn related_types(
    store: &dyn GraphStore,
    start: BTreeSet<String>,
    up: bool,
) -> Result<HashMap<String, BTreeSet<String>>> {
    let direction = if up { Direction::Out } else { Direction::In };
    let mut next: HashMap<String, BTreeSet<String>> = HashMap::new();
    let mut frontier: Vec<String> = start.iter().cloned().collect();
    let mut seen = start;
    for _ in 0..LEVELS {
        if frontier.is_empty() {
            break;
        }
        let edges = store.edges(&frontier, &[EdgeType::Inherits, EdgeType::Implements], direction)?;
        frontier.clear();
        for e in edges.into_iter().filter(|e| e.method != method::UNRESOLVED) {
            let (at, to) = if up { (e.from, e.to) } else { (e.to, e.from) };
            if seen.insert(to.clone()) {
                frontier.push(to.clone());
            }
            next.entry(at).or_default().insert(to);
        }
    }
    Ok(next)
}

/// What a call is made on, as far as it says which method runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum On<'s> {
    /// `super().refund()`, `Provider.refund(self)`, `Provider().refund()`: the method that
    /// it names and no other.
    ThatType,
    /// `self.refund()`: an object of the type it is written in, or of one below that.
    Itself,
    /// `CardProvider(key).refund()`: an object that is `made` of the type of this name. A
    /// variable that is written as one, `card: CardProvider`, can be of a type below that too.
    Of { name: &'s str, made: bool },
    /// `provider.refund()`: an object of any type below.
    Any,
}

/// An object by the id of its type. One that is not `made` of just that can be of a type below.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Object<'t> {
    of: &'t str,
    made: bool,
}

/// The calls that are written in some symbols, by the id of these.
struct Sites {
    calls: HashMap<String, Vec<CallSite>>,
    /// The type of the variable that a call is made on, where the source says it, by the
    /// caller, the line and the variable.
    typed: HashMap<(String, i64, String), String>,
}

impl Sites {
    fn read<'a>(store: &dyn GraphStore, callers: impl Iterator<Item = &'a String>) -> Result<Sites> {
        let callers: Vec<String> = callers.cloned().collect();
        let (mut calls, mut typed) = (HashMap::new(), HashMap::new());
        if !callers.is_empty() {
            for site in store.calls_made_by(&callers, MOST_SITES)? {
                let of_caller: &mut Vec<CallSite> = calls.entry(site.caller_id.clone()).or_default();
                of_caller.push(site);
            }
            for f in store.facts_of(&callers, fact::TYPED)? {
                typed.insert((f.symbol_id, f.line, f.key), f.detail);
            }
        }
        Ok(Sites { calls, typed })
    }

    /// The objects that `caller` calls `named` on, a method of `owner`. An edge has the line of
    /// the first of its calls: those behind it count too.
    fn objects<'t>(
        &self,
        call: &EdgeRec,
        named: &NodeRec,
        owner: &'t NodeRec,
        caller: Option<&NodeRec>,
        family: &'t Family,
    ) -> BTreeSet<Object<'t>> {
        let any = Object {
            of: &owner.id,
            made: false,
        };
        let sites = self.calls.get(&call.from).into_iter().flatten();
        let of_this = sites.filter(|s| s.name == named.name && s.line >= call.start_line);
        let mut objects = BTreeSet::new();
        let mut is_told = false;
        for site in of_this {
            is_told = true;
            objects.extend(match self.made_on(site, owner) {
                On::ThatType => None,
                On::Any => Some(any),
                // In a type below `self` is an object of that type, or of one below it.
                On::Itself => {
                    let below = caller.and_then(|n| written_in(n, &family.types(&owner.id)));
                    below.map(|of| Object { of, made: false }).or(Some(any))
                }
                On::Of { name, made } if name == owner.name => (!made || is_open(owner)).then_some(any),
                On::Of { name, made } => match family.below(&owner.id, name) {
                    Some(of) => Some(Object {
                        of: &of.id,
                        made: made && !is_open(of),
                    }),
                    // The object of another type is one that another method of the name is called on.
                    None if site.line > call.start_line => None,
                    None => Some(any),
                },
            });
        }
        if objects.contains(&any) || !is_told {
            return BTreeSet::from([any]);
        }
        objects
    }

    fn made_on<'s>(&'s self, site: &'s CallSite, owner: &NodeRec) -> On<'s> {
        let place = (site.caller_id.clone(), site.line, site.receiver.clone());
        match (made_on(site, owner), self.typed.get(&place)) {
            (On::Any, Some(written)) => type_in(written).map_or(On::Any, |(name, made)| On::Of { name, made }),
            (on, _) => on,
        }
    }
}

/// Nothing is made of an interface, and `Gateway::charge(&stripe)` on a trait of Rust runs the
/// method of the object.
fn is_open(of: &NodeRec) -> bool {
    of.kind == kind::INTERFACE
}

/// The type that a text names, `cards.CardProvider`, and whether it makes an object of it,
/// `CardProvider(key)`. A type begins with a capital. What begins with a small letter gives an
/// object that is of another one: `make_card()`.
fn type_in(text: &str) -> Option<(&str, bool)> {
    let (path, made) = match text.split_once('(') {
        None => (text, false),
        Some((maker, rest)) if rest.ends_with(')') && !rest.contains(").") => (maker, true),
        Some(_) => return None,
    };
    let name = last_part(path);
    let begins = name.trim_start_matches('_');
    begins.starts_with(char::is_uppercase).then_some((name, made))
}

/// `Provider` of `payments.Provider`.
fn last_part(path: &str) -> &str {
    path.rsplit(['.', ':', '\\']).next().unwrap_or(path)
}

fn made_on<'s>(site: &'s CallSite, owner: &NodeRec) -> On<'s> {
    if matches!(site.receiver.as_str(), "" | "self") {
        return On::Itself;
    }
    let above = match site.file_path.rsplit('.').next() {
        Some("cs") => "base",
        Some("php") => "parent",
        _ => "super",
    };
    // `Provider`, `payments.Provider(key)`, `super<Provider>`.
    let last = last_part(site.receiver.split(['(', '<']).next().unwrap_or_default());
    if last == above || (last == owner.name && !is_open(owner)) {
        return On::ThatType;
    }
    // `CardProvider(key).refund()`, and `CardProvider.refund(card)` runs what that type has too.
    type_in(&site.receiver).map_or(On::Any, |(name, _)| On::Of { name, made: true })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_a_call_is_made_on_says_which_method_runs() {
        let class = NodeRec::bare("p", NodeLabel::Symbol, "Provider", "shop.Provider", kind::CLASS);
        let is = |file: &str, receiver: &str, on: On| {
            let site = CallSite {
                file_path: file.to_string(),
                receiver: receiver.to_string(),
                ..CallSite::default()
            };
            assert_eq!(made_on(&site, &class), on, "{file}: {receiver}");
        };
        for receiver in [
            "super()",
            "super(Stripe, self)",
            "Provider",
            "shop.Provider",
            "Provider(key)",
        ] {
            is("a.py", receiver, On::ThatType);
        }
        is("A.kt", "super<Provider>", On::ThatType);
        is("A.cs", "base", On::ThatType);
        is("a.php", "parent", On::ThatType);
        is("a.py", "self", On::Itself);
        is("A.java", "", On::Itself);
        let name = "_FakeProvider";
        is("a.py", "_FakeProvider()", On::Of { name, made: true });
        let name = "CardProvider";
        for receiver in ["CardProvider(key)", "cards.CardProvider()", "CardProvider"] {
            is("a.py", receiver, On::Of { name, made: true });
        }
        // `base` and `parent` are names like any other where they are no words of the language.
        for receiver in [
            "base",
            "parent",
            "self.inner",
            "provider",
            "providers.get(name)",
            "self.Provider.first",
            "make_card()",
            "CardProvider(key).inner()",
        ] {
            is("a.py", receiver, On::Any);
        }
        let interface = NodeRec {
            kind: kind::INTERFACE.to_string(),
            ..class.clone()
        };
        let site = CallSite {
            file_path: "a.rs".to_string(),
            receiver: "Provider".to_string(),
            ..CallSite::default()
        };
        let name = "Provider";
        assert_eq!(made_on(&site, &interface), On::Of { name, made: true });
    }
}
