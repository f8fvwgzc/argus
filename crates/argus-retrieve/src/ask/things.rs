//! What there is: where a name is defined, how many of a kind there are, and what is known about one thing.

use super::answers::*;
use super::calls::calls;
use super::covers::tests;
use super::data::{tables, users, ROUTES_KNOWN, TABLES_KNOWN};
use super::forms::{Access, Asked, Form, Name, Things};
use super::guess::{Guess, ABOUT_ROUTES};
use super::services::services;
use super::uses::{callers, requests};
use super::{
    a_word, candidate, count_of, first_of, kind_word, kinds_of, named, number, refused, Answer, Asking, Group, Row,
    Subject, CONSTANTS_KNOWN, STOPPED_EARLY,
};
use crate::definitions;
use crate::members::{self, Member};
use crate::names::display_name;
use crate::ontology::{Certainty, Given};
use crate::roles::Roles;
use crate::whole_type::also_written_in;
use anyhow::Result;
use argus_core::{kind, method, Direction, EdgeType, NodeLabel, NodeRec};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use NodeLabel::{ApiEndpoint, DbTable, File, Queue, Service, Symbol};

// ---------------------------------------------------------------------------
// Where is X defined
// ---------------------------------------------------------------------------

impl Asking<'_> {
    /// A queue, and a table that no file describes, has no place in the graph. It
    /// gets the first one that uses it, by file and line.
    pub(super) fn placed(&self, mut nodes: Vec<NodeRec>) -> Result<Vec<NodeRec>> {
        let ids: Vec<String> = nodes
            .iter()
            .filter(|n| matches!(n.label, DbTable | Queue) && n.file_path.is_empty())
            .map(|n| n.id.clone())
            .collect();
        let types = [
            EdgeType::ReadsFrom,
            EdgeType::WritesTo,
            EdgeType::Publishes,
            EdgeType::Consumes,
        ];
        let mut first: HashMap<String, (String, i64, i64)> = HashMap::new();
        for e in self.store.edges(&ids, &types, Direction::In)? {
            let at = (e.evidence_file, e.start_line, e.end_line);
            let seen = first.entry(e.to).or_insert_with(|| at.clone());
            if at < *seen {
                *seen = at;
            }
        }
        for n in &mut nodes {
            if let Some((path, line, end)) = first.remove(&n.id) {
                (n.file_path, n.start_line, n.end_line) = (path, line, end);
            }
        }
        Ok(nodes)
    }
}

/// Whether a file describes the table: it is in a database then, and not only
/// named by code.
fn is_described(n: &NodeRec) -> bool {
    n.label == DbTable && !n.kind.is_empty()
}

/// Everything that can have a place.
const ANY: [NodeLabel; 6] = [Symbol, File, ApiEndpoint, DbTable, Queue, Service];

pub(super) fn defined(a: &mut Asking, asked: &Asked) -> Result<Answer> {
    let Some(name) = asked.names.first() else {
        return Ok(refused("The question names nothing."));
    };
    let found = match a.wanted.first().cloned() {
        Some(id) => match a.chosen(&id, name, &ANY)? {
            Ok(n) => vec![n],
            Err(no) => return Ok(no),
        },
        None => a.found_for(name)?,
    };
    // Code is defined somewhere, and so is a table that a file describes. Any
    // other table and a queue are only named by the code that uses them, and a
    // service is a folder: beside something that has a place of its own they are
    // another meaning of the name, not one more place.
    let rank = |n: &NodeRec| match n.label {
        Symbol | File | ApiEndpoint => 0,
        DbTable if is_described(n) => 0,
        DbTable | Queue => 1,
        _ => 2,
    };
    let Some(best) = found.iter().map(rank).min() else {
        let members = match name.hint {
            None => members::called(a.store, &name.text)?,
            Some(_) => Vec::new(),
        };
        return match members.is_empty() {
            true => a.nothing_called(name, &ANY),
            false => inside(a, name, &members),
        };
    };
    let (found, others): (Vec<NodeRec>, Vec<NodeRec>) = found.into_iter().partition(|n| rank(n) == best);
    a.others.extend(others);
    let mut found = a.placed(found)?;
    let roles = Roles::read(a.store)?;
    found.sort_by_cached_key(|n| (roles.place(n), n.file_path.clone(), n.start_line));
    let ids: Vec<String> = found.iter().map(|n| n.id.clone()).collect();
    let further = definitions::others(a.store, &ids);
    let rows: Vec<Row> = found
        .iter()
        .map(|n| {
            let (mut text, via) = match n.label {
                Symbol if n.signature.is_empty() => (format!("{} {}", n.kind, display_name(n)), "defined"),
                Symbol => (n.signature.clone(), "defined"),
                File => (format!("file {}", n.file_path), "file"),
                ApiEndpoint => (format!("endpoint {}", n.name), "declared"),
                DbTable if is_described(n) => (format!("table {}", display_name(n)), "described"),
                // Any other table or queue is known from the code that uses it.
                _ => (format!("{} {}", kind_word(n), display_name(n)), "first named"),
            };
            if n.label == Symbol {
                text.push_str(roles.mark(&n.file_path));
                text.push_str(&definitions::named(further.get(&n.id).map_or(&[], Vec::as_slice)));
            }
            Row {
                text,
                name: candidate(n).name,
                path: n.file_path.clone(),
                line: n.start_line,
                end_line: n.end_line,
                via: via.to_string(),
                chain: Vec::new(),
                id: n.id.clone(),
            }
        })
        .collect();
    let places: Vec<String> = rows
        .iter()
        .filter(|r| !r.path.is_empty())
        .map(|r| {
            if r.line > 0 {
                format!("{}:{}", r.path, r.line)
            } else {
                r.path.clone()
            }
        })
        .collect();
    let places = first_of(&places, HEADLINE_NAMES);
    let (title, headline) = match (best, found.as_slice()) {
        (0, [n]) if n.label == File => ("Defined in", format!("`{}` is a file of this repository.", n.file_path)),
        (0, [n]) => (
            "Defined in",
            format!("`{}` is defined in {places} ({}).", name.text, kind_word(n)),
        ),
        (0, _) => (
            "Defined in",
            format!(
                "`{}` is defined in {}: {places}.",
                name.text,
                count_of(rows.len(), "place", "places")
            ),
        ),
        (1, [n]) => (
            "First named in",
            format!(
                "`{}` is {} the code uses.{}",
                name.text,
                a_word(kind_word(n)),
                if places.is_empty() {
                    String::new()
                } else {
                    format!(" The first place that names it is {places}.")
                }
            ),
        ),
        (1, _) => (
            "First named in",
            format!(
                "`{}` is {} the code uses. They are first named in {places}.",
                name.text,
                kinds_of(&found)
            ),
        ),
        _ => (
            "What it is",
            format!("`{}` is a service of this repository.", name.text),
        ),
    };
    let group = a.group(title, Certainty::Certain, rows);
    // A type can stand in more places than the one that has its name.
    for n in found.iter().filter(|n| n.label == Symbol).take(HEADLINE_NAMES) {
        if let Some(places) = also_written_in(a.store, n)? {
            a.note(places);
        }
    }
    if name.hint.is_none() {
        if let Some(also) = also_inside(&members::called(a.store, &name.text)?) {
            a.note(also);
        }
    }
    a.finish(
        Form::Defined,
        format!("Where `{}` is defined", name.text),
        headline,
        vec![group],
    )
}

/// Said beside the symbols of a name that fields or columns have too.
fn also_inside(members: &[Member]) -> Option<String> {
    let first = members.first()?;
    let place = format!("{} ({}:{})", first.what_it_is(), first.file, first.line);
    Some(match members.len() {
        1 => format!("`{}` is also {place}.", first.name),
        n => format!("`{}` is also in {n} types and tables, for example {place}.", first.name),
    })
}

/// Where a name stands that nothing in the graph has: a field, a member of an enum,
/// a column of a table.
fn inside(a: &mut Asking, name: &Name, members: &[Member]) -> Result<Answer> {
    let roles = Roles::read(a.store)?;
    let row = |m: &Member| Row {
        text: format!("{}{}", m.in_a_list(), roles.mark(&m.file)),
        name: candidate(&m.owner).name,
        path: m.file.clone(),
        line: m.line,
        end_line: m.line,
        via: "defined".to_string(),
        chain: Vec::new(),
        id: m.owner.id.clone(),
    };
    let places: Vec<String> = members.iter().map(|m| format!("{}:{}", m.file, m.line)).collect();
    let headline = match members {
        [m] => format!("`{}` is {}, in {}.", m.name, m.what_it_is(), places[0]),
        _ => format!(
            "`{}` is in {}: {}.",
            members[0].name,
            count_of(members.len(), "type or table", "types and tables"),
            first_of(&places, HEADLINE_NAMES)
        ),
    };
    let group = a.group("Defined in", Certainty::Certain, members.iter().map(row).collect());
    a.finish(
        Form::Defined,
        format!("Where `{}` is defined", name.text),
        headline,
        vec![group],
    )
}

// ---------------------------------------------------------------------------
// How many, and which
// ---------------------------------------------------------------------------

impl Asking<'_> {
    /// Of these endpoints the ones to which no certain link leads: where they are served, or
    /// what handles them, is a guess.
    fn guessed_routes(&self, endpoints: &[NodeRec]) -> Result<HashSet<String>> {
        let ids: Vec<String> = endpoints.iter().map(|n| n.id.clone()).collect();
        let handled = self.store.edges(&ids, &[EdgeType::ExposesApi], Direction::In)?;
        let mut guessed: HashSet<String> = handled.iter().map(|e| e.to.clone()).collect();
        for e in handled.iter().filter(|e| e.method == method::STATIC) {
            guessed.remove(&e.to);
        }
        Ok(guessed)
    }
}

pub(super) fn things(a: &mut Asking, asked: &Asked) -> Result<Answer> {
    let Some(what) = asked.things else {
        return Ok(refused("The question does not say what to count."));
    };
    let counting = asked.form == Form::Count;
    let label = match what {
        Things::Endpoints => Some(ApiEndpoint),
        Things::Tables => Some(DbTable),
        Things::Queues => Some(Queue),
        Things::Services => Some(Service),
        _ => None,
    };
    let word = match what {
        Things::Files => ("file", "files"),
        Things::Symbols => ("symbol", "symbols"),
        Things::Functions => ("function or method", "functions and methods"),
        Things::Classes => ("class", "classes"),
        Things::Constants => ("constant", "constants"),
        Things::Endpoints => ("endpoint", "endpoints"),
        Things::Tables => ("table", "tables"),
        Things::Queues => ("queue", "queues"),
        Things::Services => ("service", "services"),
        Things::Tests => ("test", "tests"),
    };
    let understood = format!(
        "{} {} the graph holds",
        if counting { "How many" } else { "Which" },
        word.1
    );
    let row = |n: &NodeRec| Row {
        text: display_name(n),
        name: candidate(n).name,
        path: n.file_path.clone(),
        line: n.start_line,
        end_line: n.end_line,
        via: kind_word(n).to_string(),
        chain: Vec::new(),
        id: n.id.clone(),
    };
    if let Some(label) = label {
        let all: Vec<NodeRec> = a
            .store
            .nodes_by_label(label, 100_000)?
            .into_iter()
            .filter(|n| n.kind != kind::UNRESOLVED)
            .collect();
        let mut all = a.placed(all)?;
        // The store orders those of one name by their ids, which say nothing.
        all.sort_by(|a, b| (&a.name, &a.file_path, a.start_line).cmp(&(&b.name, &b.file_path, b.start_line)));
        let mut in_tests = 0;
        if label == ApiEndpoint {
            // Tests declare endpoints of their own; they come last.
            let mut tested: HashMap<String, bool> = HashMap::new();
            for n in &all {
                if !tested.contains_key(&n.file_path) {
                    tested.insert(n.file_path.clone(), a.is_test_file(&n.file_path)?);
                }
            }
            all.sort_by_key(|n| tested.get(&n.file_path) == Some(&true));
            in_tests = all.iter().filter(|n| tested.get(&n.file_path) == Some(&true)).count();
        }
        let guessed = match label {
            ApiEndpoint => a.guessed_routes(&all)?,
            _ => HashSet::new(),
        };
        let mut headline = if all.is_empty() {
            format!("The graph knows no {} in this repository.", word.0)
        } else {
            let names: BTreeSet<String> = all.iter().map(display_name).collect();
            let with = match names.len() {
                one_each if one_each == all.len() => String::new(),
                fewer => format!(" with {}", count_of(fewer, "name", "different names")),
            };
            format!(
                "The graph knows {}{with}: {}.",
                count_of(all.len(), word.0, word.1),
                named(all.iter().map(display_name), 6)
            )
        };
        if !guessed.is_empty() {
            headline.push_str(&format!(
                " {} not certain.",
                count_of(guessed.len(), "of them is", "of them are")
            ));
            a.note(ABOUT_ROUTES);
        }
        if label != Service {
            if in_tests > 0 {
                headline.push_str(&format!(
                    " {} declared in test code.",
                    count_of(in_tests, "of them is", "of them are")
                ));
            }
            if label == DbTable {
                a.note(TABLES_KNOWN);
                a.note("A name that a query gives to a part of itself can be among them.");
            } else {
                a.note(format!(
                    "Only {} whose name is written in code that was read are known; one that is put together when the \
                     program runs is not.",
                    word.1
                ));
            }
            if label == ApiEndpoint {
                a.note(ROUTES_KNOWN);
            }
        } else {
            a.note("A service is a top folder of the repository with files that Argus reads, as the index was set up.");
        }
        let (open, sure): (Vec<&NodeRec>, Vec<&NodeRec>) = all.iter().partition(|n| guessed.contains(&n.id));
        let rows = |nodes: Vec<&NodeRec>| nodes.into_iter().map(row).collect();
        let title = capital(word.1);
        let not_certain = format!("{title}, {}", Guess::Route.words());
        let groups = vec![
            a.group(&title, Certainty::Certain, rows(sure)),
            a.group(&not_certain, Certainty::Maybe, rows(open)),
        ];
        return a.finish(asked.form, understood, headline, groups);
    }
    if what == Things::Files {
        let total = a.files.len();
        let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
        for f in &a.files {
            *kinds.entry(argus_index::lang_of(f).unwrap_or("other")).or_default() += 1;
        }
        let mut kinds: Vec<(&str, usize)> = kinds.into_iter().collect();
        kinds.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
        let mut shown: Vec<String> = kinds
            .iter()
            .take(6)
            .map(|(k, n)| format!("{} {k}", number(*n)))
            .collect();
        let rest: usize = kinds.iter().skip(6).map(|(_, n)| n).sum();
        if rest > 0 {
            shown.push(format!("{} in other languages", number(rest)));
        }
        let headline = format!(
            "{} indexed: {}.",
            count_of(total, "file is", "files are"),
            shown.join(", ")
        );
        a.note(
            "Files that are ignored by git, generated, too large, or in a language that is not read are not counted.",
        );
        let groups = if counting {
            Vec::new()
        } else {
            let rows: Vec<Row> = a
                .files
                .iter()
                .map(|f| Row {
                    text: f.clone(),
                    name: f.clone(),
                    path: f.clone(),
                    line: 1,
                    end_line: 1,
                    via: argus_index::lang_of(f).unwrap_or("file").to_string(),
                    chain: Vec::new(),
                    id: argus_core::file_id(f),
                })
                .collect();
            vec![a.group("Files", Certainty::Certain, rows)]
        };
        return a.finish(asked.form, understood, headline, groups);
    }
    let counts = a.store.symbol_counts()?;
    let of = |kinds: &[&str], test: Option<bool>| -> usize {
        counts
            .iter()
            .filter(|(k, t, _)| kinds.contains(&k.as_str()) && test.is_none_or(|w| w == *t))
            .map(|(_, _, n)| usize::try_from(*n).unwrap_or(0))
            .sum()
    };
    const CODE: &[&str] = &[
        kind::FUNCTION,
        kind::METHOD,
        kind::CLASS,
        kind::INTERFACE,
        kind::TYPE,
        kind::ENUM,
        kind::CONSTANT,
    ];
    const CALLABLE: &[&str] = &[kind::FUNCTION, kind::METHOD];
    let headline = match what {
        Things::Symbols => {
            let parts: Vec<String> = CODE
                .iter()
                .filter(|k| of(&[k], None) > 0)
                .map(|k| count_of(of(&[k], None), k, &many(k)))
                .collect();
            format!(
                "The graph holds {}: {}. {} in test code.",
                count_of(of(CODE, None), "symbol", "symbols"),
                in_words(&parts),
                count_of(of(CODE, Some(true)), "of them is", "of them are")
            )
        }
        Things::Functions => format!(
            "The graph holds {} and {}. {} in test code.",
            count_of(of(&[kind::FUNCTION], None), "function", "functions"),
            count_of(of(&[kind::METHOD], None), "method", "methods"),
            count_of(of(CALLABLE, Some(true)), "of them is", "of them are")
        ),
        Things::Classes => format!(
            "The graph holds {}. {} in test code.",
            count_of(of(&[kind::CLASS], None), "class", "classes"),
            count_of(of(&[kind::CLASS], Some(true)), "of them is", "of them are")
        ),
        Things::Constants => {
            let all = count_of(of(&[kind::CONSTANT], None), "constant", "constants");
            // Those of Python's tests are not kept, so that there are none here says nothing.
            match of(&[kind::CONSTANT], Some(true)) {
                0 => format!("The graph holds {all}."),
                tested => format!(
                    "The graph holds {all}. {} in test code.",
                    count_of(tested, "of them is", "of them are")
                ),
            }
        }
        _ => format!(
            "Test code holds {}. Helpers and fixtures are among them: the graph does not tell them from tests.",
            count_of(of(CALLABLE, Some(true)), "function and method", "functions and methods")
        ),
    };
    if matches!(what, Things::Symbols | Things::Constants) {
        a.note(format!("Constants are only those {CONSTANTS_KNOWN}."));
    }
    if what != Things::Constants {
        a.note("Functions and classes that are made when the program runs are not counted.");
    }
    let groups = if counting {
        Vec::new()
    } else {
        let (kinds, test): (&[&str], Option<bool>) = match what {
            Things::Symbols => (CODE, None),
            Things::Functions => (CALLABLE, None),
            Things::Classes => (&[kind::CLASS], None),
            Things::Constants => (&[kind::CONSTANT], None),
            _ => (CALLABLE, Some(true)),
        };
        let total = of(kinds, test);
        // Only the first rows are shown: no more is read than it takes to have them.
        let mut rows: Vec<Row> = Vec::new();
        for path in a.files.iter().filter(|f| super::links::is_code(f)) {
            if rows.len() >= a.opts.rows {
                break;
            }
            for n in a.store.symbols_of_file(path)? {
                if kinds.contains(&n.kind.as_str()) && test.is_none_or(|t| t == n.is_test) {
                    rows.push(row(&n));
                }
            }
        }
        rows.truncate(a.opts.rows);
        let more = total.saturating_sub(rows.len());
        vec![Group {
            title: capital(word.1),
            certainty: Certainty::Certain,
            rows,
            more,
        }]
    };
    a.finish(asked.form, understood, headline, groups)
}

pub(super) fn many(kind: &str) -> String {
    if kind == kind::CLASS {
        "classes".to_string()
    } else {
        format!("{kind}s")
    }
}

// ---------------------------------------------------------------------------
// A name alone
// ---------------------------------------------------------------------------

/// Rows per group of a card: an overview, each part can be asked for alone.
pub(super) const CARD_ROWS: usize = 8;

pub(super) fn card(a: &mut Asking, x: &Subject) -> Result<Answer> {
    let placed = a.placed(vec![x.node.clone()])?;
    let n = placed.first().unwrap_or(&x.node);
    let place = Row {
        text: if n.signature.is_empty() {
            format!("{} {}", kind_word(n), display_name(n))
        } else {
            n.signature.clone()
        },
        name: candidate(n).name,
        path: n.file_path.clone(),
        line: n.start_line,
        end_line: n.end_line,
        via: match n.label {
            DbTable if is_described(n) => "described",
            DbTable | Queue => "first named",
            _ => "defined",
        }
        .into(),
        chain: Vec::new(),
        id: n.id.clone(),
    };
    let mut groups = vec![a.group("What it is", Certainty::Certain, vec![place])];
    // The other forms, each in its own words, cut to their first rows.
    let asked = Asked {
        form: Form::Callers,
        access: Access::Any,
        names: Vec::new(),
        things: None,
    };
    let mut headline = match n.label {
        Symbol => format!(
            "{} is {} in {}:{}.",
            x.name(),
            a_word(kind_word(n)),
            n.file_path,
            n.start_line
        ),
        File => format!("{} is a file.", x.name()),
        _ => format!("{} is {}.", x.name(), a_word(kind_word(n))),
    };
    if n.label == Symbol && !n.doc.is_empty() {
        headline.push_str(&format!(" Its comment says: {}", n.doc.trim()));
        if !headline.ends_with(['.', '!', '?']) {
            headline.push('.');
        }
    }
    let others = a.others.clone();
    let mut add = |part: Answer, prefix: &str| {
        if let Answer::Given(found) = part {
            headline.push(' ');
            headline.push_str(found.headline.trim_end_matches(STOPPED_EARLY).trim_end());
            for mut g in found.groups {
                let total = g.rows.len() + g.more;
                g.rows.truncate(CARD_ROWS);
                g.more = total - g.rows.len();
                g.title = format!("{prefix}{}", g.title);
                groups.push(g);
            }
        }
    };
    match n.label {
        Service => {
            add(services(a, Form::Card, x, Given::To)?, "");
            add(services(a, Form::Card, x, Given::From)?, "");
        }
        DbTable | Queue => add(users(a, &asked, x)?, ""),
        ApiEndpoint => {
            add(requests(a, x)?, "");
            add(tables(a, Access::Any, x)?, "");
        }
        Symbol | File if n.kind == kind::SECTION => {}
        Symbol | File => {
            add(callers(a, x)?, "Used by: ");
            add(calls(a, Form::Card, x)?, "Uses: ");
            if n.label == Symbol && !n.is_test {
                add(tests(a, x)?, "Tests: ");
            }
        }
        NodeLabel::Repository => {}
    }
    a.others = others;
    a.finish(
        Form::Card,
        format!("What the graph knows about {}", introduced(n)),
        headline,
        groups,
    )
}
