//! Routers that are put under a prefix somewhere else, and the whole route of
//! what is registered in them.
//!
//! A fact says in which lines a route is registered, and another one that the
//! routes of some function, class or file get a prefix. The two are joined here
//! by the symbol around the registration. What the indexer cannot say is on
//! which of several routers in one file a route is registered.

use crate::edges::Prov;
use crate::imports::Slot;
use crate::lookup::{At, Resolver};
use crate::routes::{has_hole, join_prefixes};
use crate::symbols::{Index, Lang, Want};
use crate::targets::{Named, Targets};
use crate::written::{folder_of, Written};
use argus_core::{fact, kind, lang, CallSite, FactSite, SymbolRec};
use std::collections::{BTreeMap, HashMap, HashSet};

/// How many mounts are followed from a route outwards.
const LEVELS: usize = 8;

/// A router with more prefixes than this is no router of a real program.
const MOST_PREFIXES: usize = 256;

/// A prefix of a whole route, and how sure the way to it is.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Prefix {
    pub text: String,
    pub prov: Prov,
}

struct Mount<'a> {
    prefix: &'a str,
    /// Where the mount is written: its own routes can be under a prefix too.
    by: Vec<&'a SymbolRec>,
    prov: Prov,
    is_test: bool,
}

/// What a mount gives its prefix to.
struct Router<'a> {
    symbol: &'a SymbolRec,
    /// The variable of the file that holds the router; "" for a function, a
    /// class, or a file as a whole.
    variable: &'a str,
}

/// What a file says about its routers with variables, so as to notice two.
#[derive(Default)]
struct Mounted<'a> {
    mounts: Vec<Mount<'a>>,
    variables: HashSet<&'a str>,
}

pub(crate) struct Mounts<'a> {
    around: Around<'a>,
    /// Symbol id -> who mounts it.
    by_router: HashMap<&'a str, Mounted<'a>>,
    /// The names of the mounts whose router can be one that was not found, with
    /// the family of languages they are written in.
    unfollowed: HashSet<(&'a str, &'a str)>,
    /// The symbols whose own routes may be under a prefix that is not known, or
    /// not be served at all: a mount that cannot be followed has their name, or
    /// they are [`idle`].
    in_doubt: HashSet<&'a str>,
    /// file -> the mounted routers of other files that it imports. A route of
    /// the file can be registered on one of them (`from shop import blueprint`).
    imported: HashMap<&'a str, BTreeMap<&'a str, &'a SymbolRec>>,
    /// Symbol id -> its prefixes, once they were asked for.
    known: HashMap<&'a str, Option<Vec<Prefix>>>,
    /// Mounts whose router is not found, and those that fit several.
    pub external: usize,
    pub ambiguous: usize,
}

impl<'a> Mounts<'a> {
    /// `facts` are in a fixed order.
    pub fn new(targets: &Targets<'_, 'a>, facts: &[&'a FactSite], calls: &[CallSite]) -> Mounts<'a> {
        let ix = targets.resolver.ix;
        let mounts = || facts.iter().copied().filter(|f| f.kind == fact::API_MOUNT);
        let mut found = Mounts {
            around: Around::default(),
            by_router: HashMap::new(),
            unfollowed: HashSet::new(),
            in_doubt: idle(ix, facts, calls),
            imported: HashMap::new(),
            known: HashMap::new(),
            external: 0,
            ambiguous: 0,
        };
        if mounts().next().is_none() && found.in_doubt.is_empty() {
            return found;
        }
        let registered = || {
            let kinds = [fact::API_MOUNT, fact::API_EXPOSE, fact::API_DOCUMENTED];
            facts.iter().filter(move |f| kinds.contains(&f.kind.as_str()))
        };
        found.around = Around::new(ix, registered().map(|f| f.file_path.as_str()).collect());
        for f in mounts() {
            let by = found.around.registrars(ix, f);
            let Some(user) = ix.sym(&f.symbol_id).or_else(|| by.first().copied()) else {
                continue;
            };
            let found_router = router(targets, user, f);
            // What a `use` of Rust hands on is not read, so a router that is not
            // found can be of the project. In the others it is one of a package.
            let is_open = match found_router {
                Named::One(..) => false,
                _ if ix.lang_name(&f.file_path) == lang::RUST => true,
                Named::Several => !f.key.trim().is_empty(),
                Named::Nothing => false,
            };
            if let Some(written) = Written::of(&f.target).filter(|_| is_open) {
                found.unfollowed.insert((ix.family(&f.file_path), written.name));
            }
            match found_router {
                Named::One(router, prov) => {
                    let mounted = found.by_router.entry(&router.symbol.id).or_default();
                    mounted.variables.insert(router.variable);
                    mounted.mounts.push(Mount {
                        prefix: &f.key,
                        prov: prov.weaker(Prov::written(f.literal && !has_hole(&f.key))),
                        is_test: by.first().is_some_and(|s| s.is_test),
                        by,
                    });
                }
                Named::Several => found.ambiguous += 1,
                Named::Nothing => found.external += 1,
            }
        }
        for f in registered().filter(|_| !found.unfollowed.is_empty()) {
            let around = found.around.registrars(ix, f).into_iter();
            let named = around.filter(|s| s.kind != kind::MODULE && found.may_name(ix, s));
            let named: Vec<&str> = named.map(|s| s.id.as_str()).collect();
            found.in_doubt.extend(named);
        }
        found.note_imported(targets.resolver, facts);
        found
    }

    fn note_imported(&mut self, resolver: &Resolver<'_, 'a>, facts: &[&'a FactSite]) {
        let (ix, imports) = (resolver.ix, resolver.imports);
        let of_kind = |kind| {
            facts
                .iter()
                .filter(move |f| f.kind == kind)
                .map(|f| f.file_path.as_str())
        };
        // A file that mounts a router has an application of its own.
        let mounting: HashSet<&str> = of_kind(fact::API_MOUNT).collect();
        let routes: HashSet<&str> = of_kind(fact::API_EXPOSE).filter(|f| !mounting.contains(f)).collect();
        if self.by_router.is_empty() {
            return;
        }
        for (file, from, name) in imports.bound_names() {
            if !routes.contains(file) {
                continue;
            }
            let Some((origin, variable)) = imports.origin_of(from, name, &|_, _| false) else {
                continue;
            };
            let Some(router) = ix.module_of(origin).filter(|_| origin != file) else {
                continue;
            };
            let mounted = self.by_router.get(router.id.as_str());
            if mounted.is_some_and(|m| m.variables.contains(variable)) {
                self.imported.entry(file).or_default().insert(&router.id, router);
            }
        }
    }

    /// Whether a mount names this symbol itself. One in a test says nothing
    /// about the program.
    pub fn names(&self, symbol: &SymbolRec) -> bool {
        let mounted = self.by_router.get(symbol.id.as_str());
        mounted.is_some_and(|m| m.mounts.iter().any(|m| symbol.is_test || !m.is_test))
    }

    /// Whether a mount that could not be followed has the name of this symbol.
    pub fn may_name(&self, ix: &Index, symbol: &SymbolRec) -> bool {
        let family = ix.family(&symbol.file_path);
        self.unfollowed.contains(&(family, symbol.name.as_str()))
    }

    /// How sure the routes are that nothing is seen to put under a prefix.
    fn at_the_end(&self, around: &[&SymbolRec]) -> Prov {
        match around.iter().any(|s| self.in_doubt.contains(s.id.as_str())) {
            true => Prov::INFERRED_BARE,
            false => Prov::SAME_FILE,
        }
    }

    /// The prefixes of a route that the fact registers: one for each way its
    /// router is mounted, and an empty one when it is mounted nowhere.
    pub fn prefixes(&mut self, ix: &Index<'a>, f: &FactSite) -> Vec<Prefix> {
        let bare = |prov| {
            vec![Prefix {
                text: String::new(),
                prov,
            }]
        };
        if self.by_router.is_empty() && self.in_doubt.is_empty() {
            return bare(Prov::SAME_FILE);
        }
        let around = self.around.registrars(ix, f);
        let mut sure = Prov::SAME_FILE;
        let router = self.mounted_among(&around).or_else(|| {
            let is_outermost = around.last().is_some_and(|s| s.kind == kind::MODULE);
            let imported = self.imported.get(f.file_path.as_str()).filter(|_| is_outermost)?;
            sure = Prov::INFERRED_BARE;
            imported.values().next().copied().filter(|_| imported.len() == 1)
        });
        let Some(router) = router else {
            return bare(sure.weaker(self.at_the_end(&around)));
        };
        let id = router.id.as_str();
        if !self.known.contains_key(id) {
            let mut found = Vec::new();
            let mut way = Way {
                routers: vec![id],
                prefixes: Vec::new(),
            };
            let complete = self.collect(router, &mut way, Prov::SAME_FILE, &mut found);
            found.sort_by(|a, b| {
                a.text
                    .cmp(&b.text)
                    .then(b.prov.confidence.total_cmp(&a.prov.confidence))
            });
            found.dedup_by(|b, a| a.text == b.text);
            self.known.insert(id, complete.then_some(found));
        }
        let Some(found) = &self.known[id] else {
            return bare(Prov::INFERRED_BARE);
        };
        let as_sure = |p: &Prefix| Prefix {
            text: p.text.clone(),
            prov: p.prov.weaker(sure),
        };
        found.iter().map(as_sure).collect()
    }

    /// The first of some symbols, from the inside out, that is mounted.
    fn mounted_among(&self, around: &[&'a SymbolRec]) -> Option<&'a SymbolRec> {
        around
            .iter()
            .copied()
            .find(|s| self.by_router.contains_key(s.id.as_str()))
    }

    /// Follows every way from a router outwards. False when there are too many.
    fn collect(&self, router: &'a SymbolRec, way: &mut Way<'a>, prov: Prov, found: &mut Vec<Prefix>) -> bool {
        let mounted = &self.by_router[router.id.as_str()];
        let mut counted = mounted
            .mounts
            .iter()
            .filter(|m| router.is_test || !m.is_test)
            .peekable();
        if counted.peek().is_none() {
            return way.ends(prov, found);
        }
        if way.prefixes.len() == LEVELS {
            return way.ends(prov.weaker(Prov::INFERRED_BARE), found);
        }
        // Two routers in one file: which of them has the route is not known.
        let prov = match mounted.variables.len() {
            1 => prov,
            _ => prov.weaker(Prov::INFERRED_BARE),
        };
        let mut goes_on = false;
        for mount in counted {
            let next = self.mounted_among(&mount.by);
            if next.is_some_and(|n| way.routers.contains(&n.id.as_str())) {
                continue;
            }
            goes_on = true;
            let prov = prov.weaker(mount.prov);
            way.prefixes.push(mount.prefix);
            let complete = match next {
                Some(next) => {
                    way.routers.push(&next.id);
                    let complete = self.collect(next, way, prov, found);
                    way.routers.pop();
                    complete
                }
                None => way.ends(prov.weaker(self.at_the_end(&mount.by)), found),
            };
            way.prefixes.pop();
            if !complete {
                return false;
            }
        }
        // Mounted only by what it mounts itself.
        goes_on || way.ends(prov.weaker(Prov::INFERRED_BARE), found)
    }
}

/// The functions of Rust that register routes though nobody asks for them: they
/// are not called, and no router names them. Only in a service with a `main` in
/// which another one is followed to the end, because a program can also begin in
/// a function that an attribute marks (`#[launch]`).
fn idle<'a>(ix: &Index<'a>, facts: &[&'a FactSite], calls: &[CallSite]) -> HashSet<&'a str> {
    let targets = |kind: &'static str| {
        let facts = facts.iter().filter(move |f| f.kind == kind);
        facts.filter_map(|f| Some(Written::of(&f.target)?.name))
    };
    let mounted: HashSet<&str> = targets(fact::API_MOUNT).collect();
    let handlers: HashSet<&str> = targets(fact::API_EXPOSE).collect();
    let called: HashSet<&str> = calls.iter().map(|c| c.name.as_str()).collect();
    let registering = facts
        .iter()
        .filter(|f| f.kind == fact::API_MOUNT || f.kind == fact::API_EXPOSE)
        .filter_map(|f| ix.sym(&f.symbol_id))
        .filter(|s| s.kind == kind::FUNCTION && !s.is_test && ix.lang_name(&s.file_path) == lang::RUST);
    let registering: Vec<&SymbolRec> = registering.collect();
    let is_main = |s: &&SymbolRec| s.name == "main";
    let is_end =
        |s: &&&SymbolRec| is_main(s) || (called.contains(s.name.as_str()) && !mounted.contains(s.name.as_str()));
    let followed: HashSet<&str> = registering.iter().filter(is_end).map(|s| s.service.as_str()).collect();
    let mains = ix.named_iter("main", Want::Callable);
    let programs: HashSet<&str> = mains.map(|s| s.service.as_str()).collect();
    let is_idle = |s: &&SymbolRec| {
        let name = s.name.as_str();
        let is_named = is_main(s) || [&called, &mounted, &handlers].iter().any(|names| names.contains(name));
        !is_named && followed.contains(s.service.as_str()) && programs.contains(s.service.as_str())
    };
    registering.into_iter().filter(is_idle).map(|s| s.id.as_str()).collect()
}

/// The routers from a route outwards, and the prefixes they are given.
struct Way<'a> {
    routers: Vec<&'a str>,
    prefixes: Vec<&'a str>,
}

impl Way<'_> {
    fn ends(&self, prov: Prov, found: &mut Vec<Prefix>) -> bool {
        found.push(Prefix {
            text: join_prefixes(self.prefixes.iter().rev().copied()),
            prov,
        });
        found.len() <= MOST_PREFIXES
    }
}

/// What a mount names: a function, method or class that registers routes, or
/// the file that has the router in a variable.
fn router<'a>(targets: &Targets<'_, 'a>, user: &SymbolRec, f: &'a FactSite) -> Named<Router<'a>> {
    let resolver: &Resolver<'_, 'a> = targets.resolver;
    let (ix, imports) = (resolver.ix, resolver.imports);
    let file = f.file_path.as_str();
    let is_path = f.target.ends_with(".php") || f.target.ends_with(".rb");
    let Some(written) = Written::of(&f.target).filter(|_| !is_path) else {
        let path = f.target.trim().trim_start_matches("./");
        let near = match folder_of(file) {
            "" => path.to_string(),
            folder => format!("{folder}/{path}"),
        };
        return of_file(ix, path, "", Prov::IMPORTED).or_else(|| of_file(ix, &near, "", Prov::IMPORTED));
    };
    let of_symbol = |symbol: &'a SymbolRec| Router { symbol, variable: "" };
    match targets.callable_near(user, At::fact(user, f), &written) {
        Named::One(symbol, prov) => return Named::One(of_symbol(symbol), prov),
        Named::Several => return Named::Several,
        Named::Nothing => {}
    }
    // The first name of a path is the one that the file imports.
    let sureness = |path: &str| imports.prov(file, path.split('.').next().unwrap_or(path));
    let module = |module: Slot<&'a str>, prov| match module {
        Slot::One(path) if path != file => of_file(ix, path, "", prov),
        Slot::One(_) => Named::Nothing,
        Slot::Ambiguous => Named::Several,
    };
    let whole = f.target.trim().trim_end_matches("()");
    if let Some(found) = imports.module_path(ix, file, whole) {
        return module(found, sureness(whole));
    }
    let bound = match written.prefix {
        "" => imports.name(file, written.name),
        prefix => imports.module_path(ix, file, prefix).map(|found| match found {
            Slot::One(path) => Slot::One((path, written.name)),
            Slot::Ambiguous => Slot::Ambiguous,
        }),
    };
    match bound {
        Some(Slot::One((from, name))) => {
            // Nothing tells where a variable is defined: it is in the file that
            // does not only hand it on.
            return match imports.origin_of(from, name, &|_, _| false) {
                Some((origin, variable)) if origin != file => of_file(ix, origin, variable, sureness(whole)),
                _ => Named::Nothing,
            };
        }
        Some(Slot::Ambiguous) => return Named::Several,
        None => {}
    }
    if resolver.leaves_repository(file, written.prefix, written.name) {
        return Named::Nothing;
    }
    let lang = ix.lang(file);
    if lang == Lang::Python {
        if let Some(found) = imports.python_module(ix, file, whole) {
            return module(Slot::One(&found.file.path), found.prov());
        }
    }
    // In Python and JavaScript a name that is not imported is a variable here.
    let only_members = lang != Lang::Other;
    match targets.callable_by_name(user, At::fact(user, f), &written, only_members) {
        Named::One(symbol, prov) => Named::One(of_symbol(symbol), prov),
        Named::Several => Named::Several,
        Named::Nothing => Named::Nothing,
    }
}

fn of_file<'a>(ix: &Index<'a>, path: &str, variable: &'a str, prov: Prov) -> Named<Router<'a>> {
    match ix.module_of(path) {
        Some(symbol) => Named::One(Router { symbol, variable }, prov),
        None => Named::Nothing,
    }
}

/// Which symbols are around a line, for the files where somebody asks.
#[derive(Default)]
struct Around<'a> {
    /// file -> its symbols by first line, the longer first, each with the place
    /// of the one around it.
    by_file: BTreeMap<&'a str, Vec<(&'a SymbolRec, Option<usize>)>>,
}

impl<'a> Around<'a> {
    fn new(ix: &Index<'a>, files: HashSet<&'a str>) -> Around<'a> {
        let mut by_file: BTreeMap<&str, Vec<(&SymbolRec, Option<usize>)>> = BTreeMap::new();
        for s in ix.symbols() {
            let file = s.file_path.as_str();
            let is_code = s.kind != kind::DOCUMENT && s.kind != kind::SECTION;
            if is_code && files.contains(file) {
                by_file.entry(file).or_default().push((s, None));
            }
        }
        for symbols in by_file.values_mut() {
            let module = |s: &SymbolRec| s.kind != kind::MODULE;
            symbols.sort_by(|(a, _), (b, _)| {
                let key = |s: &SymbolRec| (s.start_line, -s.end_line, module(s), s.qualified_name.len());
                key(a).cmp(&key(b)).then_with(|| a.id.cmp(&b.id))
            });
            let mut open: Vec<usize> = Vec::new();
            for i in 0..symbols.len() {
                let start = symbols[i].0.start_line;
                while open.last().is_some_and(|o| symbols[*o].0.end_line < start) {
                    open.pop();
                }
                symbols[i].1 = open.last().copied();
                open.push(i);
            }
        }
        Around { by_file }
    }

    /// The symbols that a route in this line can be registered in, from the
    /// inside out. The first holds the line. The next ones count when it is no
    /// code that runs there: a handler with the route in a decorator above it,
    /// or a class.
    fn registrars(&self, ix: &Index<'a>, f: &FactSite) -> Vec<&'a SymbolRec> {
        let file = f.file_path.as_str();
        let symbols = self.by_file.get(file).map_or(&[][..], Vec::as_slice);
        let innermost = |line: i64| {
            let before = symbols.partition_point(|(s, _)| s.start_line <= line);
            let mut at = before.checked_sub(1);
            while let Some(i) = at.filter(|i| symbols[*i].0.end_line < line) {
                at = symbols[i].1;
            }
            at
        };
        let (mut line, mut at) = (f.line, innermost(f.line));
        // A symbol of Rust begins below its attributes, and the route can be in one:
        // then the line is in no function. Otherwise it is where the route is
        // registered, and the symbol can be a handler further down.
        let handler = ix.sym(&f.symbol_id).filter(|s| s.start_line > line);
        if let Some(handler) = handler.filter(|_| ix.lang_name(file) == lang::RUST) {
            if at.is_none_or(|i| is_scope(symbols[i].0)) {
                line = handler.start_line;
                at = innermost(line);
            }
        }
        let mut found = Vec::new();
        while let Some(i) = at {
            let (symbol, around) = symbols[i];
            found.push(symbol);
            let is_above = line > f.line || is_decorator(symbol, f.line);
            if !is_scope(symbol) && !(symbol.id == f.symbol_id && is_above) {
                return found;
            }
            at = around;
        }
        // The module symbol of a file can end before its last line.
        let outermost = ix.module_of(file).or_else(|| ix.sym(&f.symbol_id));
        found.extend(outermost.filter(|o| !found.iter().any(|s| s.id == o.id)));
        found
    }
}

/// True for what holds functions and runs no code of its own.
fn is_scope(symbol: &SymbolRec) -> bool {
    let kind = symbol.kind.as_str();
    matches!(kind, kind::CLASS | kind::INTERFACE | kind::ENUM | kind::MODULE)
}

/// True when a line of a symbol is a decorator or an annotation above it.
fn is_decorator(symbol: &SymbolRec, line: i64) -> bool {
    let nth = usize::try_from(line - symbol.start_line).unwrap_or(0);
    match symbol.body.lines().nth(nth) {
        Some(text) => ["@", "[", "#["].iter().any(|sign| text.trim_start().starts_with(sign)),
        None => line == symbol.start_line,
    }
}
