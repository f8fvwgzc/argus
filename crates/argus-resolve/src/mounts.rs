//! Routers that are put under a prefix somewhere else, and the whole route of
//! what is registered in them.
//!
//! A fact says in which lines a route is registered, and another one that the
//! routes of some function, class or file get a prefix. The two are joined here
//! by the symbol around the registration. On which of several routers in one
//! file a route is registered is known when the reader of the language says it.

use crate::edges::Prov;
use crate::imports::Slot;
use crate::lookup::{At, Resolver};
use crate::routes::{has_hole, join_prefixes, join_route};
use crate::symbols::{Index, Lang, Want};
use crate::targets::{Named, Targets};
use crate::written::{folder_of, Written};
use argus_core::{fact, kind, lang, normalize_route, FactSite, SymbolRec};
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};

/// How many mounts are followed from a route outwards.
const LEVELS: usize = 8;

/// A router with more prefixes than this is no router of a real program.
const MOST_PREFIXES: usize = 256;

/// Nor is one that is put into others in more ways than this.
const MOST_WAYS: usize = 4096;

/// What a function has on the router that it is given, as if that was a variable
/// of it. No name is written like this.
const GIVEN: &str = "(given)";

/// The same for the controllers that a module of NestJS has itself.
const CONTROLLERS: &str = "(controllers)";

/// A prefix of a whole route, and how sure the way to it is.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Prefix {
    pub text: String,
    /// What the route begins with and does not have after all: the prefix of a
    /// blueprint that is registered with another one.
    cut: String,
    /// The end of the text that a module of NestJS gives to its controllers: the version
    /// of a route stands in front of that.
    of_module: String,
    /// The routes that do not get all of the text ([`fact::EXCEPT`]), and what they get.
    except: Option<(String, String)>,
    pub prov: Prov,
}

impl Prefix {
    pub fn none(prov: Prov) -> Prefix {
        Prefix {
            text: String::new(),
            cut: String::new(),
            of_module: String::new(),
            except: None,
            prov,
        }
    }

    /// The whole route of one that is registered as `route` with a method, and how sure
    /// it is.
    pub fn of(&self, route: &str, method: &str) -> (String, Prov) {
        if let Some(prefix) = self.of_exception(route, method) {
            return prefix.of(route, method);
        }
        if let (Some(outer), Some((version, rest))) = (self.around_module(), route.split_once("//")) {
            let behind = join_route(&self.of_module, rest);
            return (format!("{outer}{version}{behind}"), self.prov);
        }
        match route.strip_prefix(&self.cut) {
            Some(rest) => (join_route(&self.text, rest), self.prov),
            None => (join_route(&self.text, route), self.prov.weaker(Prov::INFERRED_BARE)),
        }
    }

    /// What this is for a route that does not get all of it. A version in front of the route
    /// is not part of its name there.
    fn of_exception(&self, route: &str, method: &str) -> Option<Prefix> {
        let (left_out, text) = self.except.as_ref()?;
        let route = route.split_once("//").map_or(route, |(_, rest)| rest);
        let whole = normalize_route(&join_route(text, route));
        let words: Vec<&str> = left_out.split(' ').collect();
        let is_it =
            |one: &[&str]| matches!(one, [of, path] if ["*", method].contains(of) && normalize_route(path) == whole);
        words.chunks(2).any(is_it).then(|| Prefix {
            text: text.clone(),
            except: None,
            ..self.clone()
        })
    }

    /// What stands in front of the path that a module gives to its controllers.
    fn around_module(&self) -> Option<&str> {
        let outer = self.text.strip_suffix(&self.of_module);
        outer.filter(|_| !self.of_module.is_empty())
    }
}

/// A router as the reader of the language tells it ([`fact::API_ROUTER`]).
#[derive(Debug, Clone, Copy, PartialEq)]
enum Which<'a> {
    /// In a variable of the file, its own or an imported one. With a comma between
    /// them all the names that other files can have for it: `router,default`.
    Variable(&'a str),
    /// Made by a function of the file.
    Made(&'a str),
    /// Given to a function of the file.
    Given(&'a str),
    /// Held by a class of the file.
    Held(&'a str),
    /// The controllers of a module of NestJS.
    Controllers(&'a str),
}

impl<'a> Which<'a> {
    fn of(written: &'a str) -> Which<'a> {
        match written.split_once('(') {
            None => Which::Variable(written),
            Some((function, ")")) => Which::Made(function),
            Some((module, ").controllers")) => Which::Controllers(module),
            Some((class, rest)) if rest.starts_with(").") => Which::Held(class),
            Some((function, _)) => Which::Given(function),
        }
    }
}

/// The names of a variable ([`Which::Variable`]).
fn names_of(variable: &str) -> impl Iterator<Item = &str> {
    variable.split(',')
}

/// The router on which something is registered.
#[derive(Debug, Clone, Copy, PartialEq)]
struct On<'a> {
    router: Which<'a>,
    /// False when it serves nothing until it is put into something else.
    is_served: bool,
}

/// What the reader tells about some lines: the key of the fact that is meant, ""
/// for all, and the router.
type Told<'a> = (&'a str, On<'a>);

struct Mount<'a> {
    prefix: &'a str,
    /// The variable whose routes get the prefix; "" for those of the whole symbol,
    /// [`GIVEN`] for those on the router that a function is given, [`CONTROLLERS`]
    /// for those of its controllers.
    variable: &'a str,
    /// The file and the symbols where the mount is written: its own routes can be
    /// under a prefix too.
    file: &'a str,
    by: Vec<&'a SymbolRec>,
    /// The routers there that it is written on, when that is known.
    on: Vec<On<'a>>,
    /// The prefix takes the place of the one that the router has itself.
    replaces: bool,
    /// The routes that do not get it ([`fact::EXCEPT`]), "" for none.
    except: &'a str,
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

impl<'a> Mounted<'a> {
    /// The mounts of the routes in one variable, or of all that there are.
    fn of(&self, variable: Option<&'a str>) -> impl Iterator<Item = &Mount<'a>> {
        self.mounts.iter().filter(move |m| match variable {
            None => ![GIVEN, CONTROLLERS].contains(&m.variable),
            Some(GIVEN | CONTROLLERS) => Some(m.variable) == variable,
            Some(variable) => m.variable.is_empty() || names_of(variable).any(|name| name == m.variable),
        })
    }
}

/// A mounted symbol, and the variable in it when that is known.
type Place<'a> = (&'a SymbolRec, Option<&'a str>);

/// The same by the id of the symbol, and whether something is served there.
type Start<'a> = (&'a str, Option<&'a str>, bool);

/// The next router on a way outwards.
struct Step<'a> {
    /// The prefix that a router has in its own file, when it is of another one.
    prefix: &'a str,
    to: Option<Place<'a>>,
    /// Whether something is served there when no mount goes on from it.
    is_served: bool,
    prov: Prov,
}

/// Where a way outwards ends.
#[derive(Debug, Clone, PartialEq)]
struct End {
    prefix: Prefix,
    /// False when it ends in a router that nobody is seen to put anywhere.
    is_served: bool,
}

/// A router of another file that a file imports: the file that has it, its
/// variable there, and how sure the import is.
struct Imported<'a> {
    router: &'a SymbolRec,
    variable: &'a str,
    prov: Prov,
}

/// What a router is in its own file.
struct Own<'a> {
    prefix: &'a str,
    literal: bool,
    /// What other files mount: the router itself, or what it is put into.
    on: Option<Which<'a>>,
}

pub(crate) struct Mounts<'a> {
    around: Around<'a>,
    /// Symbol id -> who mounts it.
    by_router: HashMap<&'a str, Mounted<'a>>,
    /// (file, line) -> the routers on which something is registered there, where
    /// the reader tells them.
    on: HashMap<(&'a str, i64), Vec<Told<'a>>>,
    /// Functions that register something on more than one of the things that they
    /// are given, by file and name: which of them a mount means is not told.
    of_several: HashSet<(&'a str, &'a str)>,
    /// The names of the mounts whose router can be one that was not found, with
    /// the family of languages they are written in.
    unfollowed: HashSet<(&'a str, &'a str)>,
    /// The symbols whose own routes may be under a prefix that is not known, or
    /// not be served at all: a mount that cannot be followed has their name, or
    /// they are [`idle`].
    in_doubt: HashSet<&'a str>,
    /// (file, variable) -> the prefixes that a router has in its own file. The
    /// routes of that file have them already, those of other files do not.
    own: HashMap<(&'a str, &'a str), Vec<Own<'a>>>,
    /// file -> the routers of other files that it imports, by the name that it
    /// has for them, as far as something is known of them. A route or a mount of
    /// the file can be on one of them (`from shop import blueprint`).
    imported: HashMap<&'a str, BTreeMap<&'a str, Imported<'a>>>,
    /// Files that mount a router, so that they have an application of their own.
    mounting: HashSet<&'a str>,
    /// Where the ways from a router end, once they were asked for.
    known: HashMap<Start<'a>, Option<Vec<End>>>,
    /// Mounts whose router is not found, and those that fit several.
    pub external: usize,
    pub ambiguous: usize,
}

impl<'a> Mounts<'a> {
    /// `facts` are in a fixed order, `called` is every name that is called.
    pub fn new(targets: &Targets<'_, 'a>, facts: &[&'a FactSite], called: &HashSet<String>) -> Mounts<'a> {
        let ix = targets.resolver.ix;
        let mounts = || facts.iter().copied().filter(|f| f.kind == fact::API_MOUNT);
        let mut found = Mounts {
            around: Around::default(),
            by_router: HashMap::new(),
            on: HashMap::new(),
            of_several: HashSet::new(),
            unfollowed: HashSet::new(),
            in_doubt: idle(ix, facts, called),
            own: HashMap::new(),
            imported: HashMap::new(),
            mounting: HashSet::new(),
            known: HashMap::new(),
            external: 0,
            ambiguous: 0,
        };
        let routers = || facts.iter().copied().filter(|f| f.kind == fact::API_ROUTER);
        let is_on = |f: &&FactSite| f.target.is_empty();
        for f in routers().filter(|f| !is_on(f)) {
            for name in names_of(&f.key) {
                let own = found.own.entry((&f.file_path, name)).or_default();
                own.push(Own {
                    prefix: &f.detail,
                    literal: f.literal,
                    // `()` is one without a name.
                    on: Some(f.target.as_str()).filter(|on| *on != "()").map(Which::of),
                });
            }
        }
        if mounts().next().is_none() && routers().next().is_none() && found.in_doubt.is_empty() {
            return found;
        }
        let registered = || {
            let kinds = [fact::API_MOUNT, fact::API_EXPOSE, fact::API_DOCUMENTED];
            facts.iter().filter(move |f| kinds.contains(&f.kind.as_str()))
        };
        found.around = Around::new(ix, registered().map(|f| f.file_path.as_str()).collect());
        let mut given: HashMap<(&str, &str), &str> = HashMap::new();
        for f in routers().filter(is_on) {
            let on = On {
                router: Which::of(&f.key),
                is_served: f.literal,
            };
            if let Which::Given(function) = on.router {
                let function = (f.file_path.as_str(), function);
                if *given.entry(function).or_insert(&f.key) != f.key {
                    found.of_several.insert(function);
                }
            }
            let told = found.on.entry((&f.file_path, f.line)).or_default();
            if !told.contains(&(f.detail.as_str(), on)) {
                told.push((&f.detail, on));
            }
        }
        let is_default = |f: &&FactSite| names_of(&f.key).any(|name| name == "default");
        let defaults: HashSet<&str> = routers().filter(is_default).map(|f| f.file_path.as_str()).collect();
        for f in mounts() {
            let by = found.around.registrars(ix, f);
            let Some(user) = ix.sym(&f.symbol_id).or_else(|| by.first().copied()) else {
                continue;
            };
            let found_router = router(targets, user, f, &defaults);
            let is_given = f.detail == fact::GIVEN;
            // What a `use` of Rust hands on is not read, so a router that is not
            // found can be of the project. In the others it is one of a package.
            let is_open = match found_router {
                Named::One(..) => false,
                _ if is_given => false,
                _ if ix.lang_name(&f.file_path) == lang::RUST => true,
                Named::Several => !f.key.trim().is_empty(),
                Named::Nothing => false,
            };
            if let Some(written) = Written::of(&f.target).filter(|_| is_open) {
                found.unfollowed.insert((ix.family(&f.file_path), written.name));
            }
            match found_router {
                // `print(app)` gives a router to a function too.
                Named::One(router, _) if is_given && router.symbol.kind == kind::MODULE => {}
                Named::Several | Named::Nothing if is_given => {}
                Named::One(router, prov) => {
                    let on = found.told(f);
                    let mounted = found.by_router.entry(&router.symbol.id).or_default();
                    let variable = match f.detail.as_str() {
                        fact::GIVEN => GIVEN,
                        fact::CONTROLLERS => CONTROLLERS,
                        _ => router.variable,
                    };
                    if variable == router.variable {
                        mounted.variables.insert(variable);
                    }
                    mounted.mounts.push(Mount {
                        prefix: &f.key,
                        variable,
                        file: &f.file_path,
                        on,
                        replaces: f.detail == fact::REPLACES,
                        except: f.detail.strip_prefix(fact::EXCEPT).unwrap_or(""),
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

    /// The routers on which the fact registers something; none when that is not
    /// told, or cannot be told apart.
    fn told(&self, f: &FactSite) -> Vec<On<'a>> {
        let told = self.on.get(&(f.file_path.as_str(), f.line));
        let told = told.map_or(&[][..], Vec::as_slice);
        let of = |key: &str| -> Vec<On> {
            let of_key = told.iter().filter(|(of, _)| *of == key);
            of_key.map(|(_, on)| *on).collect()
        };
        match of(&f.key) {
            meant if !meant.is_empty() => meant,
            _ => Some(of("")).filter(|on| on.len() == 1).unwrap_or_default(),
        }
    }

    fn note_imported(&mut self, resolver: &Resolver<'_, 'a>, facts: &[&'a FactSite]) {
        let (ix, imports) = (resolver.ix, resolver.imports);
        let is_own = |f: &&&FactSite| f.detail != fact::GIVEN;
        let mounts = facts.iter().filter(|f| f.kind == fact::API_MOUNT).filter(is_own);
        self.mounting = mounts.map(|f| f.file_path.as_str()).collect();
        if self.by_router.is_empty() && self.own.is_empty() {
            return;
        }
        let uses_routers = |f: &&&FactSite| [fact::API_EXPOSE, fact::API_MOUNT].contains(&f.kind.as_str());
        let using = facts.iter().filter(uses_routers).map(|f| f.file_path.as_str());
        let using: HashSet<&str> = using.collect();
        let mut found: Vec<(&str, &str, &str, &str, Prov)> = Vec::new();
        for [file, alias, from, name] in imports.bound_names() {
            if using.contains(file) {
                found.push((file, alias, from, name, imports.prov(file, alias)));
            }
        }
        // `@api.router.get("/books")` with the module `api`.
        for ((file, _), told) in &self.on {
            for (_, on) in told {
                let Which::Variable(written) = on.router else { continue };
                let Some((module, name)) = written.rsplit_once('.') else {
                    continue;
                };
                if let Some(Slot::One((from, prov))) = imports.module_path(ix, file, module) {
                    found.push((file, written, from, name, prov));
                }
            }
        }
        for (file, alias, from, name, prov) in found {
            let Some((origin, variable, of_way)) = imports.origin_of(from, name, &|_, _| false) else {
                continue;
            };
            let prov = prov.weaker(of_way);
            let Some(router) = ix.module_of(origin).filter(|_| origin != file) else {
                continue;
            };
            if self.is_mounted(router, variable) || self.own.contains_key(&(origin, variable)) {
                let imported = Imported { router, variable, prov };
                self.imported.entry(file).or_default().insert(alias, imported);
            }
        }
    }

    /// Whether a mount names this variable of a file.
    fn is_mounted(&self, file: &SymbolRec, variable: &str) -> bool {
        let mounted = self.by_router.get(file.id.as_str());
        mounted.is_some_and(|m| m.variables.contains(variable))
    }

    /// Whether a mount names this symbol itself. One in a test says nothing
    /// about the program.
    pub fn names(&self, symbol: &SymbolRec) -> bool {
        let mounted = self.by_router.get(symbol.id.as_str());
        mounted.is_some_and(|m| m.of(None).any(|m| symbol.is_test || !m.is_test))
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
    /// router is mounted, and an empty one when it is mounted nowhere. That one is
    /// a guess for a router that serves nothing by itself.
    pub fn prefixes(&mut self, ix: &Index<'a>, f: &FactSite) -> Vec<Prefix> {
        if self.by_router.is_empty() && self.in_doubt.is_empty() && self.own.is_empty() && self.on.is_empty() {
            return vec![Prefix::none(Prov::SAME_FILE)];
        }
        let file = f.file_path.as_str();
        let around = self.around.registrars(ix, f);
        let told = self.told(f);
        let mut steps: Vec<Step> = Vec::new();
        for on in &told {
            steps.extend(self.steps(ix, file, &around, Some(*on)));
        }
        if told.is_empty() {
            steps = self.steps(ix, file, &around, None);
            let is_outermost = around.last().is_some_and(|s| s.kind == kind::MODULE);
            if is_outermost && !self.mounting.contains(file) && steps.iter().all(|s| s.to.is_none()) {
                steps = self.perhaps_imported(file).map_or(steps, |step| vec![step]);
            }
        }
        let is_followed = steps.iter().any(|s| s.to.is_some());
        let mut ends: Vec<End> = Vec::new();
        for step in steps {
            match step.to {
                Some(to) => ends.extend(self.ends_of(ix, to, &step)),
                None => ends.push(step.end()),
            }
        }
        let sure = match is_followed {
            true => Prov::SAME_FILE,
            false => self.at_the_end(&around),
        };
        let prefixes = that_count(ends).into_iter().map(|prefix| Prefix {
            prov: prefix.prov.weaker(sure),
            ..prefix
        });
        prefixes.collect()
    }

    /// The prefixes of a route on a router that its file puts into another one, for
    /// the files that mount the router itself too. None when there is no such file.
    pub fn prefixes_in_others(&mut self, ix: &Index<'a>, f: &'a FactSite) -> Vec<Prefix> {
        let Some(file) = ix.module_of(&f.file_path) else {
            return Vec::new();
        };
        let variable = f.target.as_str();
        let mounted = self.by_router.get(file.id.as_str());
        let is_of = |m: &Mount| m.variable == variable && (file.is_test || !m.is_test);
        if !mounted.is_some_and(|m| m.mounts.iter().any(is_of)) {
            return Vec::new();
        }
        let step = Step {
            prefix: "",
            to: None,
            is_served: false,
            prov: Prov::SAME_FILE,
        };
        that_count(self.ends_of(ix, (file, Some(variable)), &step))
    }

    /// For a route of which the reader does not tell the router, in a file that
    /// imports routers: it can be on one of them. It is followed when all that are
    /// mounted are of one file.
    fn perhaps_imported(&self, file: &str) -> Option<Step<'a>> {
        let imported = self.imported.get(file)?.values();
        let mounted = imported.filter(|i| self.is_mounted(i.router, i.variable));
        let mut routers = mounted.map(|i| i.router);
        let first = routers.next();
        let is_only = routers.all(|r| first.is_some_and(|first| r.id == first.id));
        Some(Step {
            prefix: "",
            to: first.filter(|_| is_only).map(|first| (first, None)),
            is_served: true,
            prov: Prov::INFERRED_BARE,
        })
    }

    /// Where something is that is registered in a file, by one of the symbols
    /// `around` it, `on` a router when that is told.
    fn steps(&self, ix: &Index<'a>, file: &str, around: &[&'a SymbolRec], on: Option<On<'a>>) -> Vec<Step<'a>> {
        let imported = match on.map(|on| on.router) {
            Some(Which::Variable(name)) => self.imported.get(file).and_then(|of_file| of_file.get(name)),
            _ => None,
        };
        let Some(Imported { router, variable, prov }) = imported else {
            let is_of_several = match on.map(|on| on.router) {
                Some(Which::Given(function)) => self.of_several.iter().any(|one| *one == (file, function)),
                _ => false,
            };
            return vec![Step {
                prefix: "",
                to: self.mounted_among(ix, file, around, on.map(|on| on.router)),
                is_served: on.is_none_or(|on| on.is_served),
                prov: if is_of_several {
                    Prov::INFERRED_BARE
                } else {
                    Prov::SAME_FILE
                },
            }];
        };
        let theirs = router.file_path.as_str();
        let to = |on| self.mounted_among(ix, theirs, &[], Some(on));
        let Some(own) = self.own.get(&(theirs, *variable)) else {
            return vec![Step {
                prefix: "",
                to: to(Which::Variable(variable)),
                is_served: true,
                prov: *prov,
            }];
        };
        let steps = own.iter().map(|own| Step {
            prefix: own.prefix,
            to: own.on.and_then(to),
            is_served: own.on.is_none_or(|on| self.serves(theirs, on)),
            prov: prov.weaker(Prov::written(own.literal && !has_hole(own.prefix))),
        });
        steps.collect()
    }

    /// Whether a router serves what is on it without being put anywhere.
    fn serves(&self, file: &str, router: Which<'a>) -> bool {
        match router {
            Which::Given(_) => false,
            Which::Made(_) | Which::Held(_) | Which::Controllers(_) => true,
            Which::Variable(variable) => {
                let own = names_of(variable).find_map(|name| self.own.get(&(file, name)));
                !own.is_some_and(|own| own.iter().any(|own| own.on == Some(router)))
            }
        }
    }

    /// Where the ways from a mounted router end, worked out once, for what is on
    /// it behind the prefix of `step`.
    fn ends_of(&mut self, ix: &Index<'a>, place: Place<'a>, step: &Step<'a>) -> Vec<End> {
        let id = (place.0.id.as_str(), place.1, step.is_served);
        if !self.known.contains_key(&id) {
            let mut found = self.collect(ix, place, step.is_served);
            if let Some(found) = &mut found {
                found.sort_by(order);
                found.dedup_by(|b, a| is_same(a, b));
            }
            self.known.insert(id, found);
        }
        let Some(found) = &self.known[&id] else {
            return vec![End {
                prefix: Prefix::none(Prov::INFERRED_BARE),
                is_served: true,
            }];
        };
        let behind = found.iter().map(|end| {
            let Prefix { text, cut, prov, .. } = &end.prefix;
            let mut prefix = Prefix {
                prov: prov.weaker(step.prov),
                ..end.prefix.clone()
            };
            if !step.prefix.is_empty() {
                let rest = step.prefix.strip_prefix(cut.as_str()).unwrap_or(step.prefix);
                let behind = |text: &str| join_prefixes([text, rest].into_iter());
                prefix.text = behind(text);
                prefix.except = prefix.except.map(|(left_out, text)| (left_out, behind(&text)));
                prefix.cut = String::new();
            }
            End {
                prefix,
                is_served: end.is_served,
            }
        });
        behind.collect()
    }

    /// The router where something is registered, when it is mounted: the one that
    /// is told, or else the first symbol from the inside out.
    fn mounted_among(
        &self,
        ix: &Index<'a>,
        file: &str,
        around: &[&'a SymbolRec],
        on: Option<Which<'a>>,
    ) -> Option<Place<'a>> {
        let is_mounted = |(symbol, variable): &Place<'a>| {
            let mounted = self.by_router.get(symbol.id.as_str());
            mounted.is_some_and(|m| m.of(*variable).next().is_some())
        };
        let named = |name: &str| ix.one_in_file(file, name, Want::CallTarget);
        let place = match on {
            None => return around.iter().map(|s| (*s, None)).find(is_mounted),
            // What is on a variable of the file is in the file itself, whatever
            // function does it.
            Some(Which::Variable(name)) => (ix.module_of(file)?, Some(name)),
            Some(Which::Given(function)) => (named(function)?, Some(GIVEN)),
            Some(Which::Made(name) | Which::Held(name)) => (named(name)?, None),
            Some(Which::Controllers(module)) => {
                let module = named(module)?;
                let alone = Some((module, Some(CONTROLLERS)));
                alone.filter(is_mounted).unwrap_or((module, None))
            }
        };
        Some(place).filter(is_mounted)
    }

    /// The prefix that a router has itself, when a mount of it names the variable.
    fn own_prefix(&self, router: &'a SymbolRec, mount: &Mount<'a>) -> Option<&'a str> {
        let own = self.own.get(&(router.file_path.as_str(), mount.variable))?;
        match own.as_slice() {
            [own] if own.on == Some(Which::Variable(mount.variable)) => Some(own.prefix),
            _ => None,
        }
    }

    /// Where the ways from a router outwards end, `is_served` when something is served
    /// at the router itself. None when there are too many. The shortest come first, and
    /// one that says nothing new is not followed: the modules of a big program import
    /// each other in more ways than can be counted.
    fn collect(&self, ix: &Index<'a>, place: Place<'a>, is_served: bool) -> Option<Vec<End>> {
        let mut found: Vec<End> = Vec::new();
        let mut seen: HashMap<_, f64> = HashMap::new();
        let mut ways = VecDeque::from([Way::new(place, is_served)]);
        while let Some(way) = ways.pop_front() {
            for (end, next) in self.outwards(ix, &way) {
                let Some(next) = next else {
                    if !found.contains(&end) {
                        found.push(end);
                    }
                    continue;
                };
                let Prefix {
                    text,
                    of_module,
                    except,
                    ..
                } = end.prefix;
                let is_at = (next.routers.last().copied(), next.is_served);
                let sure = seen.entry((is_at, text, of_module, except, next.cut)).or_insert(-1.0);
                if *sure < next.prov.confidence {
                    *sure = next.prov.confidence;
                    ways.push_back(next);
                }
            }
            if found.len() > MOST_PREFIXES || seen.len() > MOST_WAYS {
                return None;
            }
        }
        Some(found)
    }

    /// The ways that are one router longer than this one, each with what it would be if
    /// it ended there, and those that do end.
    fn outwards(&self, ix: &Index<'a>, way: &Way<'a>) -> Vec<(End, Option<Way<'a>>)> {
        let (router, variable) = way.at;
        let mounted = &self.by_router[router.id.as_str()];
        let mut counted = mounted.of(variable).filter(|m| router.is_test || !m.is_test).peekable();
        if counted.peek().is_none() {
            return vec![(way.end(way.prov, way.is_served), None)];
        }
        let guess = way.prov.weaker(Prov::INFERRED_BARE);
        if way.routers.len() > LEVELS {
            return vec![(way.end(guess, true), None)];
        }
        // Two routers in one file: which of them has the route has to be told.
        let prov = match variable {
            None if mounted.variables.len() > 1 => guess,
            _ => way.prov,
        };
        let mut found = Vec::new();
        for mount in counted {
            let mut outer = way.clone();
            outer.prov = prov.weaker(mount.prov);
            if mount.replaces && !outer.cuts(self.own_prefix(router, mount)) {
                outer.prov = outer.prov.weaker(Prov::INFERRED_BARE);
            }
            if !mount.except.is_empty() {
                outer.except = Some((mount.except, outer.prefixes.len()));
            }
            outer.prefixes.push(mount.prefix);
            if mount.variable == CONTROLLERS {
                outer.of_module = outer.prefixes.len();
            }
            let mut steps: Vec<Step> = Vec::new();
            for on in &mount.on {
                steps.extend(self.steps(ix, mount.file, &mount.by, Some(*on)));
            }
            if mount.on.is_empty() {
                steps.extend(self.steps(ix, mount.file, &mount.by, None));
            }
            for step in steps {
                let next = step.to.map(|(next, on)| (next.id.as_str(), on));
                if next.is_some_and(|next| way.routers.contains(&next)) {
                    continue;
                }
                let mut outer = outer.clone();
                outer.prov = outer.prov.weaker(step.prov);
                outer.prefixes.push(step.prefix);
                outer.is_served = step.is_served;
                outer.routers.extend(next);
                let next = step.to.map(|to| Way {
                    at: to,
                    ..outer.clone()
                });
                let sure = match next {
                    Some(_) => outer.prov,
                    None => outer.prov.weaker(self.at_the_end(&mount.by)),
                };
                found.push((outer.end(sure, step.is_served), next));
            }
        }
        if found.is_empty() {
            // Mounted only by what it mounts itself.
            found.push((way.end(guess, way.is_served), None));
        }
        found
    }
}

impl Step<'_> {
    /// What is there when nothing goes on from it.
    fn end(&self) -> End {
        End {
            prefix: Prefix {
                text: self.prefix.to_string(),
                ..Prefix::none(self.prov)
            },
            is_served: self.is_served,
        }
    }
}

/// What an end says, but for how sure it is.
fn said(end: &End) -> (&str, &str, &str, bool, &Option<(String, String)>) {
    let prefix = &end.prefix;
    let is_open = !end.is_served;
    (&prefix.text, &prefix.cut, &prefix.of_module, is_open, &prefix.except)
}

fn order(a: &End, b: &End) -> Ordering {
    let surer = b.prefix.prov.confidence.total_cmp(&a.prefix.prov.confidence);
    said(a).cmp(&said(b)).then(surer)
}

fn is_same(a: &End, b: &End) -> bool {
    said(a) == said(b)
}

/// The prefixes of the ways that end where something is served. When none does, a
/// mount was not seen or not understood, and each is a guess.
fn that_count(mut ends: Vec<End>) -> Vec<Prefix> {
    let is_served = ends.iter().any(|end| end.is_served);
    ends.retain(|end| end.is_served || !is_served);
    ends.sort_by(order);
    ends.dedup_by(|b, a| is_same(a, b));
    let prefixes = ends.into_iter().map(|End { mut prefix, .. }| {
        if !is_served {
            prefix.prov = prefix.prov.weaker(Prov::INFERRED_BARE);
        }
        prefix
    });
    prefixes.collect()
}

/// The routers from a route outwards, and the prefixes they are given.
#[derive(Clone)]
struct Way<'a> {
    /// The last of them, and whether something is served there.
    at: Place<'a>,
    is_served: bool,
    prov: Prov,
    routers: Vec<(&'a str, Option<&'a str>)>,
    prefixes: Vec<&'a str>,
    /// How many of these are in [`Prefix::of_module`].
    of_module: usize,
    /// The routes that do not get one of these, and which one.
    except: Option<(&'a str, usize)>,
    /// What the route begins with and does not have ([`Prefix::cut`]).
    cut: &'a str,
}

impl<'a> Way<'a> {
    fn new(at: Place<'a>, is_served: bool) -> Way<'a> {
        Way {
            at,
            is_served,
            prov: Prov::SAME_FILE,
            routers: vec![(at.0.id.as_str(), at.1)],
            prefixes: Vec::new(),
            of_module: 0,
            except: None,
            cut: "",
        }
    }

    /// Takes away the prefix that the last router has itself. False when it is not
    /// known, or not at the beginning of what is there.
    fn cuts(&mut self, own: Option<&'a str>) -> bool {
        let Some(own) = own else { return false };
        let Some(last) = self.prefixes.iter_mut().rev().find(|p| !p.is_empty()) else {
            self.cut = own;
            return true;
        };
        match last.strip_prefix(own) {
            Some(rest) => {
                *last = rest;
                true
            }
            None => false,
        }
    }

    fn end(&self, prov: Prov, is_served: bool) -> End {
        let joined = |prefixes: &[&str]| join_prefixes(prefixes.iter().rev().copied());
        let without = |nth: usize| joined(&[&self.prefixes[..nth], &self.prefixes[nth + 1..]].concat());
        End {
            prefix: Prefix {
                text: joined(&self.prefixes),
                cut: self.cut.to_string(),
                of_module: joined(&self.prefixes[..self.of_module]),
                except: self.except.map(|(left_out, nth)| (left_out.to_string(), without(nth))),
                prov,
            },
            is_served,
        }
    }
}

/// The functions of Rust that register routes though nobody asks for them: they
/// are not called, and no router names them. Only in a service with a `main` in
/// which another one is followed to the end, because a program can also begin in
/// a function that an attribute marks (`#[launch]`).
fn idle<'a>(ix: &Index<'a>, facts: &[&'a FactSite], called: &HashSet<String>) -> HashSet<&'a str> {
    let targets = |kind: &'static str| {
        let facts = facts.iter().filter(move |f| f.kind == kind);
        facts.filter_map(|f| Some(Written::of(&f.target)?.name))
    };
    let mounted: HashSet<&str> = targets(fact::API_MOUNT).collect();
    let handlers: HashSet<&str> = targets(fact::API_EXPOSE).collect();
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
        let is_named = is_main(s) || called.contains(name) || mounted.contains(name) || handlers.contains(name);
        !is_named && followed.contains(s.service.as_str()) && programs.contains(s.service.as_str())
    };
    registering.into_iter().filter(is_idle).map(|s| s.id.as_str()).collect()
}

/// What a mount names: a function, method or class that registers routes, or
/// the file that has the router in a variable. `defaults` are the files that export a
/// router and nothing else.
fn router<'a>(
    targets: &Targets<'_, 'a>,
    user: &SymbolRec,
    f: &'a FactSite,
    defaults: &HashSet<&str>,
) -> Named<Router<'a>> {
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
    // Django takes one list out of a file, which can have it from another one.
    let of_list = |path: &'a str, prov: Prov| match imports.origin_of(path, fact::URL_PATTERNS, &|_, _| false) {
        _ if path == file => Named::Nothing,
        Some((origin, variable, of_way)) => of_file(ix, origin, variable, prov.weaker(of_way)),
        None => Named::Several,
    };
    if let Some(path) = f
        .target
        .strip_suffix(fact::URL_PATTERNS)
        .and_then(|p| p.strip_suffix(':'))
    {
        let found = imports.python_module(ix, file, path);
        return found.map_or(Named::Nothing, |found| of_list(&found.file.path, found.prov));
    }
    match targets.callable_near(user, At::fact(user, f), &written) {
        // A constant that holds a router: the routes are on the variable.
        Named::One(symbol, prov) if symbol.kind == kind::CONSTANT => {
            return of_file(ix, &symbol.file_path, &symbol.name, prov);
        }
        Named::One(symbol, prov) => return Named::One(of_symbol(symbol), prov),
        Named::Several => return Named::Several,
        Named::Nothing => {}
    }
    let is_function = f.detail == fact::GIVEN || f.target.ends_with(')');
    let module = |module: Slot<(&'a str, Prov)>| match module {
        Slot::One((path, prov)) if f.detail == fact::URL_PATTERNS => of_list(path, prov),
        Slot::One((path, prov)) if path != file => {
            // `require("./orders")(app)` of JavaScript calls what the file exports.
            let exported = || imports.exported(ix, path, "default", "", Want::CallTarget);
            if let Some((symbol, of_way)) = Some(()).filter(|()| is_function).and_then(|()| exported()) {
                return Named::One(of_symbol(symbol), prov.weaker(of_way));
            }
            let variable = if defaults.contains(path) { "default" } else { "" };
            of_file(ix, path, variable, prov)
        }
        Slot::One(_) => Named::Nothing,
        Slot::Ambiguous => Named::Several,
    };
    let whole = f.target.trim().trim_end_matches("()");
    if let Some(found) = imports.module_path(ix, file, whole) {
        return module(found);
    }
    let bound = match written.prefix {
        "" => imports.name(file, written.name).map(|found| match found {
            Slot::One((from, name)) => Slot::One((from, name, imports.prov(file, written.name))),
            Slot::Ambiguous => Slot::Ambiguous,
        }),
        prefix => imports.module_path(ix, file, prefix).map(|found| match found {
            Slot::One((path, prov)) => Slot::One((path, written.name, prov)),
            Slot::Ambiguous => Slot::Ambiguous,
        }),
    };
    match bound {
        Some(Slot::One((from, name, prov))) => {
            // Nothing tells where a variable is defined: it is in the file that
            // does not only hand it on.
            return match imports.origin_of(from, name, &|_, _| false) {
                Some((origin, variable, of_way)) if origin != file => {
                    of_file(ix, origin, variable, prov.weaker(of_way))
                }
                _ => Named::Nothing,
            };
        }
        Some(Slot::Ambiguous) => return Named::Several,
        None => {}
    }
    if resolver.leaves_repository(At::fact(user, f), written.prefix, written.name) {
        return Named::Nothing;
    }
    let lang = ix.lang(file);
    if lang == Lang::Python {
        if let Some(found) = imports.python_module(ix, file, whole) {
            return module(Slot::One((&found.file.path, found.prov)));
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
