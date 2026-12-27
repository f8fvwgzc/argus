//! What a pack says first: how much a change affects, which tests there are, and what the
//! graph does not know. The names stand below. No sentence says more than was looked at:
//! a number is `at least` that when more is known or may be, and nobody is said to be
//! missing who was not looked for.

use super::{count_of, is_code, is_type, use_of, Members};
use crate::ask::{folders_in_common, is_of_a_test, Guess, Named, Names, Place};
use crate::definitions::Lines;
use crate::may_run::{calls_of_bases, ThroughBases};
use crate::names::display_name;
use crate::ontology::has_message;
use crate::seeds::{Alike, StartingPoints};
use crate::traverse::{way_from, Reached, Walk};
use crate::users::is_property;
use anyhow::Result;
use argus_core::{method, EdgeRec, EdgeType, NodeLabel, NodeRec};
use argus_store::GraphStore;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// Places that a sentence names at most.
pub(super) const FEW_PLACES: usize = 3;
/// Names of base methods that a sentence has at most.
const FEW_BASES: usize = 2;

/// What was found around the starting points.
pub(super) struct Around<'a> {
    pub starts: &'a [&'a NodeRec],
    /// Who uses them, without tests ...
    pub users: &'a [&'a Reached],
    /// ... and the tests, ...
    pub tests: &'a [&'a Reached],
    /// ... those apart that are linked to them through a message, ...
    pub by_message: &'a [&'a Reached],
    /// ... and the ids of the fixtures among these.
    pub fixtures: &'a HashSet<String>,
    /// There are more users, or there can be some that nothing links.
    pub more_users: bool,
    pub more_tests: bool,
    pub more_by_message: bool,
    /// What lies between the starting points and the others, users or not.
    pub on_the_way: &'a [&'a Reached],
    /// The tests are further away than users are followed.
    pub is_far: bool,
}

/// Says of the names that the request writes which have more meanings than the pack shows.
pub(super) fn about_names(found: &StartingPoints) -> Option<String> {
    // The things of each name, and the files that have a copy of one.
    let mut shown: Vec<(&Alike, BTreeSet<(&str, &str)>)> = Vec::new();
    for (seed, alike) in found.seeds.iter().filter_map(|s| Some((s, s.alike.as_ref()?))) {
        let thing = seed.place_of.as_deref().unwrap_or(&seed.hit.id);
        let these = std::iter::once("").chain(seed.copies.iter().map(String::as_str));
        let these = these.map(|copy| (thing, copy));
        match shown.iter_mut().find(|(other, _)| *other == alike) {
            Some((_, things)) => things.extend(these),
            None => shown.push((alike, these.collect())),
        }
    }
    let shown = shown.into_iter().map(|(alike, things)| (alike, things.len()));
    let fewer = shown.filter(|(alike, shown)| *shown < alike.things);
    let fewer = fewer.map(|(alike, shown)| {
        let are = if shown == 1 { "is" } else { "are" };
        format!("{}, and {shown} of them {are} shown.", what_it_means(alike))
    });
    let said: Vec<String> = fewer.chain(about_left_out(found)).collect();
    (!said.is_empty()).then(|| format!("{} Ask for one by its class or its file.", said.join(" ")))
}

/// Names that nothing starts from, as many as the sentence about them has.
const FEW_NAMES: usize = 3;

fn what_it_means(alike: &Alike) -> String {
    let Alike { name, things, .. } = alike;
    match alike.is_member {
        true => format!("`{name}` is a field or a column of {things} things"),
        false => format!("`{name}` can mean {things} things"),
    }
}

/// One sentence for all names of which the pack shows nothing.
fn about_left_out(found: &StartingPoints) -> Option<String> {
    let names = match found.left_out.as_slice() {
        [] => return None,
        [one] => what_it_means(one),
        many => {
            let mut names: Vec<String> = many.iter().take(FEW_NAMES).map(|a| format!("`{}`", a.name)).collect();
            if many.len() > FEW_NAMES {
                names.push(count_of(many.len() - FEW_NAMES, "more name"));
            }
            format!("{} can mean many things each", in_words(&names, "and"))
        }
    };
    let none_is = match found.names_a_file {
        true => "in a file that this request names",
        false => "shown",
    };
    Some(format!("{names}, and none of them is {none_is}."))
}

/// The conclusions in a few sentences: `first` comes before them, and `about` are those of
/// [`about_users`].
pub(super) fn in_short(found: &Around, first: &[String], about: &[String]) -> Vec<String> {
    let what = match found.starts {
        [one] => format!("`{}`", display_name(one)),
        _ => "the starting points".to_string(),
    };
    let at_least = |is_more: bool| if is_more { "at least " } else { "" };
    let files = |found: &[&Reached]| {
        let files: BTreeSet<&str> = found.iter().map(|r| r.node.file_path.as_str()).collect();
        count_of(files.len(), "file")
    };
    let mut out: Vec<String> = first.iter().map(|line| format!("- {line}")).collect();
    if !found.users.is_empty() {
        let guessed = guessed(found.users, found.on_the_way);
        out.push(format!(
            "- Changing {what} affects {}{} symbol(s) in {}{}{}.",
            at_least(found.more_users),
            found.users.len(),
            files(found.users),
            by_steps(found.users),
            guessed.map_or(String::new(), |why| format!("; {why}"))
        ));
    }
    out.extend(about.iter().map(|line| format!("- {line}")));
    let far = |tests: &[&Reached]| match tests {
        [one] if found.is_far => format!(", in {} steps", one.hops),
        [nearest, ..] if found.is_far => format!(", the nearest in {} steps", nearest.hops),
        _ => String::new(),
    };
    let how = |tests: &[&Reached]| guessed(tests, found.on_the_way).map_or(String::new(), |why| format!(", {why}"));
    let it = if found.starts.len() == 1 { "it" } else { "them" };
    let are = if found.by_message.len() == 1 { "is" } else { "are" };
    let more = if found.more_by_message { "At least " } else { "" };
    let is_of_code = found.starts.iter().any(|n| is_code(n));
    let linked = found.by_message.len() - found.fixtures.len();
    if !found.tests.is_empty() {
        let others = match found.by_message.is_empty() {
            true => String::new(),
            false => format!(
                " {more}{} {are} linked to {it} through a message{}.",
                with_fixtures(linked, format!("{linked} more"), found.fixtures.len()),
                how(found.by_message)
            ),
        };
        out.push(format!(
            "- Covered by {}{} test(s) in {}{}{}.{others}",
            at_least(found.more_tests),
            found.tests.len(),
            files(found.tests),
            far(found.tests),
            how(found.tests)
        ));
    } else if !found.by_message.is_empty() {
        // That no test runs it says something of code, and not of a test or a file.
        let (nobody, it) = match is_of_code {
            true => {
                let but = match found.more_tests {
                    true => ", but not all that may lead there is known",
                    false => "",
                };
                (format!("No test is known to run {what}{but}. "), it)
            }
            false => (String::new(), what.as_str()),
        };
        out.push(format!(
            "- {nobody}{more}{} in {} {are} linked to {it} through a message{}{}.",
            with_fixtures(linked, count_of(linked, "test"), found.fixtures.len()),
            files(found.by_message),
            far(found.by_message),
            how(found.by_message)
        ));
    } else if is_of_code {
        out.push(match found.more_tests {
            true => format!("- No test was found that reaches {what}, but not all that may lead there is known."),
            false => format!("- The graph knows no test that reaches {what}."),
        });
    }
    if !out.is_empty() {
        out.insert(0, "\n## In short".to_string());
    }
    out
}

/// `2 tests and 1 fixture`, with what is `said` of the tests, which can be none. A fixture serves
/// the tests beside it and is no test.
pub(crate) fn with_fixtures(tests: usize, said: String, fixtures: usize) -> String {
    let fixtures = (fixtures > 0).then(|| count_of(fixtures, "fixture"));
    let all: Vec<String> = (tests > 0).then_some(said).into_iter().chain(fixtures).collect();
    all.join(" and ")
}

/// How far away the code is that uses the starting points: `, directly` or `: 3
/// directly, 4 in 2 steps`.
fn by_steps(users: &[&Reached]) -> String {
    let mut steps: BTreeMap<u8, usize> = BTreeMap::new();
    for r in users {
        *steps.entry(r.hops).or_default() += 1;
    }
    let way = |hops: &u8| match hops {
        1 => "directly".to_string(),
        hops => format!("in {hops} steps"),
    };
    match steps.len() {
        1 => steps.keys().map(|hops| format!(", {}", way(hops))).collect(),
        _ => {
            let parts: Vec<String> = steps.iter().map(|(hops, n)| format!("{n} {}", way(hops))).collect();
            format!(": {}", parts.join(", "))
        }
    }
}

/// `3 of them matched by name only`: how many of `found` rest on a guess, and on which.
/// `None` when all of them are sure.
pub(crate) fn guessed(found: &[&Reached], on_the_way: &[&Reached]) -> Option<String> {
    let guesses: Vec<&Reached> = found.iter().copied().filter(|r| r.method != method::STATIC).collect();
    if guesses.is_empty() {
        return None;
    }
    let by_id: HashMap<&str, &Reached> = on_the_way.iter().map(|r| (r.node.id.as_str(), *r)).collect();
    let why = guesses.iter().map(|r| {
        let way = way_from(r, &by_id).into_iter();
        let links: Vec<Guess> = way.filter(|e| e.method != method::STATIC).map(Guess::of).collect();
        match links.is_empty() {
            // Two pieces of code that meet at the name of a table.
            true => Guess::Other,
            false => Guess::of_all(links.into_iter()),
        }
    });
    let why = match Guess::of_all(why) {
        Guess::Route => Guess::Other,
        why => why,
    };
    Some(match guesses.len() {
        1 if found.len() == 1 => why.words().to_string(),
        n if n == found.len() => format!("all {}", why.words()),
        n => format!("{n} of them {}", why.words()),
    })
}

/// `tests`, and apart from them those that are linked to a starting point through a message.
pub(super) fn by_message_apart<'a>(
    tests: Vec<&'a Reached>,
    on_the_way: &[&'a Reached],
) -> (Vec<&'a Reached>, Vec<&'a Reached>) {
    let by_id: HashMap<&str, &Reached> = on_the_way.iter().map(|r| (r.node.id.as_str(), *r)).collect();
    tests.into_iter().partition(|r| !has_message(way_from(r, &by_id)))
}

/// Who is known to use a starting point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Users {
    Nobody,
    Tests,
    Code,
}

/// What the links do not say of a starting point.
struct Open<'a> {
    of: Vec<&'a NodeRec>,
    users: Users,
    /// Methods of the types above that are called like it, ...
    bases: Vec<String>,
    /// ... how many call them, and may run it that way, ...
    callers: usize,
    /// ... and a place in each file where they do.
    at: Vec<Place>,
    named: Named,
}

/// What a pack is made of, for the sentences about who uses its starting points.
pub(super) struct Links<'a> {
    pub starts: &'a [&'a NodeRec],
    /// How the starting points are named, by their ids.
    pub names: &'a HashMap<&'a str, String>,
    pub members: &'a Members,
    pub uses: &'a Walk,
    pub used_by: &'a Walk,
    pub defined: &'a HashMap<String, Vec<Lines>>,
}

/// A sentence for each starting point of which the links do not tell all: nobody is known to
/// use it, or tests alone, or code that calls the same method of a base type may run it.
/// Those of which the same is to be said share one. In a small pack one place stands for
/// all. The second result: whether such a call is among what is said.
pub(super) fn about_users(
    store: &dyn GraphStore,
    names: &Names,
    links: &Links,
    is_small: bool,
) -> Result<(Vec<String>, bool)> {
    let code: Vec<&NodeRec> = links.starts.iter().copied().filter(|n| is_code(n)).collect();
    let mut through = links.through_bases(store, &code)?;
    let mut open: Vec<Open> = Vec::new();
    for n in &code {
        let found = through.remove(&n.id).unwrap_or_default();
        open.push(Open {
            of: vec![n],
            users: links.users_of(n),
            bases: found.bases.iter().map(display_name).collect(),
            callers: found.callers.len(),
            at: near_places(n, &found),
            named: Named::Unknown,
        });
    }
    let is_silent = |o: &&mut Open| o.users != Users::Code && o.callers == 0;
    let unused: Vec<&NodeRec> = open.iter_mut().filter(is_silent).map(|o| o.of[0]).collect();
    let named = names.in_text(&unused, links.defined)?;
    for (o, named) in open.iter_mut().filter(is_silent).zip(named) {
        o.named = match (o.users, named) {
            // That a test names it is known.
            (Users::Tests, Named::At(places)) => without_tests(places),
            (_, named) => named,
        };
    }
    open.retain(|o| o.users != Users::Code || o.callers > 0);
    let is_through = open.iter().any(|o| o.callers > 0);
    let mut said: Vec<Open> = Vec::new();
    for o in open {
        match said.iter_mut().find(|other| other.is_like(&o)) {
            Some(other) => other.of.extend(o.of),
            None => said.push(o),
        }
    }
    let shown = if is_small { 1 } else { FEW_PLACES };
    Ok((
        said.iter().map(|o| o.sentence(links.names, shown)).collect(),
        is_through,
    ))
}

impl Links<'_> {
    /// Whether calls whose target is not known have the name of a starting point, or of
    /// something in it. Any of them may be one more user.
    pub(super) fn has_open_calls(&self, names: &Names) -> Result<bool> {
        let code = self.starts.iter().copied().filter(|n| is_code(n));
        let mut of: Vec<NodeRec> = code.chain(self.members.0.values().map(|(_, n)| n)).cloned().collect();
        of.sort_by(|a, b| a.id.cmp(&b.id));
        let users = self.used_by.edges.iter().map(use_of).map(|(user, _)| user.to_string());
        let known: HashSet<String> = users.chain(of.iter().map(|n| n.id.clone())).collect();
        names.has_open_calls(&of, &known)
    }

    fn users_of(&self, n: &NodeRec) -> Users {
        let is_it = |id: &str| self.members.whole(id) == n.id;
        // A message on a queue runs what consumes it.
        let consumes = |e: &EdgeRec| e.edge_type == EdgeType::Consumes && is_it(&e.from);
        if self.uses.edges.iter().any(consumes) {
            return Users::Code;
        }
        let reached = self.used_by.reached.iter().map(|r| &r.node);
        let nodes: HashMap<&str, &NodeRec> = reached
            .chain(self.starts.iter().copied())
            .map(|n| (n.id.as_str(), n))
            .collect();
        let mut users = Users::Nobody;
        for (user, used) in self.used_by.edges.iter().map(use_of) {
            // A function that calls itself has no user by that, and a class none by its own methods.
            if !is_it(used) || is_it(user) {
                continue;
            }
            match nodes.get(self.members.whole(user)) {
                Some(n) if n.is_test => users = Users::Tests,
                // A table is written by it and does not use it.
                Some(n) if matches!(n.label, NodeLabel::DbTable | NodeLabel::Queue) => {}
                // One that found no place among so many: who it is was not looked at.
                Some(_) | None => return Users::Code,
            }
        }
        users
    }

    /// For each of `starts`, by its id, the production code that calls the same method of a
    /// base type, and so may run it or a method of it. Who uses it by a link is left out.
    fn through_bases(&self, store: &dyn GraphStore, starts: &[&NodeRec]) -> Result<HashMap<String, ThroughBases>> {
        let members = self.members.0.values().map(|(_, n)| n);
        let nodes: Vec<NodeRec> = starts.iter().copied().chain(members).cloned().collect();
        let direct: HashSet<(&str, &str)> = self.used_by.edges.iter().map(use_of).collect();
        let direct: HashSet<(&str, &str)> = direct
            .into_iter()
            .map(|(user, used)| (user, self.members.whole(used)))
            .collect();
        let mut calls: BTreeMap<&str, Vec<EdgeRec>> = BTreeMap::new();
        let found = calls_of_bases(store, &nodes)?;
        for (id, call) in &found {
            let whole = self.members.whole(id);
            let is_known = direct.contains(&(call.from.as_str(), whole)) || self.members.whole(&call.from) == whole;
            if !is_known {
                calls.entry(whole).or_default().push(call.clone());
            }
        }
        let mut out = HashMap::new();
        for (id, calls) in calls {
            let mut found = ThroughBases::of(store, calls)?;
            found.callers.retain(|(_, caller)| !caller.is_test);
            if !found.callers.is_empty() {
                out.insert(id.to_string(), found);
            }
        }
        Ok(out)
    }
}

/// A place in each file where one of the callers is, those near to `n` first.
fn near_places(n: &NodeRec, found: &ThroughBases) -> Vec<Place> {
    let calls = found.callers.iter().map(|(call, _)| call);
    let mut at: Vec<Place> = calls.map(|e| (e.evidence_file.clone(), e.start_line)).collect();
    at.sort();
    at.dedup_by(|a, b| a.0 == b.0);
    at.sort_by_key(|(path, _)| Reverse(folders_in_common(path, &n.file_path)));
    at
}

/// The places that are in no test: a name that only tests have besides says nothing more.
fn without_tests(mut places: Vec<Place>) -> Named {
    places.retain(|(path, _)| !is_of_a_test(path));
    match places.is_empty() {
        true => Named::Nowhere,
        false => Named::At(places),
    }
}

/// The first `shown` of these places, and that there are more.
fn first_places(all: &[Place], shown: usize) -> String {
    let first = all.iter().take(shown).map(|(path, line)| format!("{path}:{line}"));
    let more = (all.len() > shown).then(|| "...".to_string());
    first.chain(more).collect::<Vec<_>>().join(", ")
}

impl Open<'_> {
    /// Whether the same is to be said of both. In a sentence for several things of one name
    /// the places near the first of them come first.
    fn is_like(&self, other: &Open) -> bool {
        let (one, two) = (self.of[0], other.of[0]);
        let is_named_alike = match (&self.named, &other.named) {
            (Named::At(here), Named::At(there)) => one.name == two.name && here.len() == there.len(),
            (Named::Elsewhere, Named::Elsewhere) => one.name == two.name,
            (Named::Nowhere, Named::Nowhere) => {
                argus_index::lang_of(&one.file_path) == argus_index::lang_of(&two.file_path)
            }
            (here, there) => here == there,
        };
        is_property(one) == is_property(two)
            && self.users == other.users
            && (&self.bases, self.callers) == (&other.bases, other.callers)
            && is_named_alike
    }

    /// `The graph knows no user of Cart.total, but ...`, with at most `shown` places.
    fn sentence(&self, names: &HashMap<&str, String>, shown: usize) -> String {
        let named = |n: &&NodeRec| names.get(n.id.as_str()).cloned();
        let names: Vec<String> = self.of.iter().filter_map(named).collect();
        let is_one = self.of.len() == 1;
        let name = &self.of[0].name;
        if self.callers > 0 {
            let callers = format!(
                "{} of {} may run",
                count_of(self.callers, "caller"),
                first_bases(&self.bases)
            );
            let at = first_places(&self.at, shown);
            let it = match is_one {
                true if is_type(self.of[0]) => "one of its methods",
                true => "it",
                false => "one of them",
            };
            return match self.users {
                Users::Nobody => {
                    let names = in_words(&names, "or");
                    format!("The graph knows no direct user of {names}, but {callers} {it}: {at}")
                }
                Users::Tests => {
                    let names = in_words(&names, "and");
                    format!("Only tests are known to use {names} directly, but {callers} {it}: {at}")
                }
                Users::Code if is_one && is_type(self.of[0]) => {
                    format!("{callers} a method of {} too: {at}", names[0])
                }
                Users::Code => format!("{callers} {} too: {at}", in_words(&names, "or")),
            };
        }
        let known = match self.users {
            Users::Tests => format!("Only tests are known to use {}", in_words(&names, "and")),
            // Who reads one is mostly not known: a name behind a dot says nothing of its type.
            _ if is_property(self.of[0]) => match is_one {
                true => format!("{} is a property, and the graph knows no reader of it", names[0]),
                false => format!(
                    "{} are properties, and the graph knows no reader of them",
                    in_words(&names, "and")
                ),
            },
            _ => format!("The graph knows no user of {}", in_words(&names, "or")),
        };
        match &self.named {
            Named::Unknown => {
                let these = if is_one { "the name" } else { "these names" };
                format!("{known}, but not every place with {these} was looked at.")
            }
            Named::Nowhere => {
                let (whose, it) = if is_one { ("its", "it") } else { ("their", "them") };
                format!("{known}, and no other code of {whose} language names {it}.")
            }
            Named::Elsewhere => {
                format!("{known}, and what names `{name}` is linked to something else of that name.")
            }
            Named::At(places) => {
                let files = count_of(places.len(), "file");
                let at = first_places(places, shown);
                format!("{known}, but the name `{name}` is also in {files}: {at}")
            }
        }
    }
}

/// `` `Provider.refund` and 2 more ``
fn first_bases(bases: &[String]) -> String {
    let mut names: Vec<String> = bases.iter().take(FEW_BASES).map(|name| format!("`{name}`")).collect();
    if bases.len() > FEW_BASES {
        names.push(format!("{} more", bases.len() - FEW_BASES));
    }
    in_words(&names, "and")
}

/// `a`, `a and b`, `a, b and c`.
fn in_words(names: &[String], and: &str) -> String {
    match names {
        [first @ .., last] if !first.is_empty() => format!("{} {and} {last}", first.join(", ")),
        _ => names.concat(),
    }
}
