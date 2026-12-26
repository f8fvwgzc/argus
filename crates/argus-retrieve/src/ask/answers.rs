//! One answer per form. Each gathers rows that the graph proves, rows that it
//! only guesses, and what it does not know, and says the three apart.

use super::calls::calls;
use super::covers::tests;
use super::data::{endpoints, tables, users};
use super::forms::{Asked, Form};
use super::guess::Guess;
use super::impact::impact;
use super::links::{is_common, Loose};
use super::services::services;
use super::things::{card, defined, things};
use super::uses::{callers, requests};
use super::way::path;
use super::{
    chain_row, count_of, edge_row, first_of, kind_word, named, refused, Answer, Asking, Group, Meant, Row, Subject,
};
use crate::names::display_name;
use crate::ontology::{Certainty, Derived, Given};
use crate::second_names::{self, SecondName};
use anyhow::Result;
use argus_core::{kind, EdgeRec, NodeLabel, NodeRec};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use NodeLabel::{ApiEndpoint, DbTable, File, Queue, Service, Symbol};

/// Names written out in a headline.
pub(super) const HEADLINE_NAMES: usize = 3;

pub(super) fn answer(a: &mut Asking, asked: &Asked) -> Result<Answer> {
    let labels: &[NodeLabel] = match asked.form {
        Form::Count | Form::List => return things(a, asked),
        Form::Path => return path(a, asked),
        Form::Defined => return defined(a, asked),
        Form::EndpointsOfTable => &[DbTable, Symbol],
        Form::Tables => &[ApiEndpoint, Symbol, Service, File],
        Form::TableUsers => &[DbTable, Queue],
        Form::Tests => &[Symbol, ApiEndpoint, File, DbTable],
        Form::Dependents | Form::Dependencies => &[Service, Symbol, ApiEndpoint, DbTable, Queue, File],
        Form::Callers | Form::Calls | Form::Impact | Form::Card => {
            &[Symbol, ApiEndpoint, DbTable, Queue, Service, File]
        }
    };
    let Some(name) = asked.names.first() else {
        return Ok(refused("The question names nothing."));
    };
    let x = match a.meant(name, 0, labels)? {
        Meant::One(x) => x,
        Meant::Instead(mut other) => {
            if let Answer::Given(choice) = &mut other {
                choice.form = asked.form;
            }
            return Ok(other);
        }
    };
    match (asked.form, x.node.label) {
        (Form::Callers | Form::Dependents, Service) => services(a, asked.form, &x, Given::To),
        (Form::Callers | Form::TableUsers, DbTable | Queue) => users(a, asked, &x),
        (Form::Callers, ApiEndpoint) => requests(a, &x),
        (Form::Callers, _) => callers(a, &x),
        (Form::Calls | Form::Dependencies, Service) => services(a, asked.form, &x, Given::From),
        (Form::Calls | Form::Dependencies, DbTable | Queue) => Ok(refused(format!(
            "{} is a {}: it calls nothing. Ask who reads or who writes it.",
            x.name(),
            kind_word(&x.node)
        ))),
        (Form::Calls | Form::Dependencies, _) => calls(a, asked.form, &x),
        (Form::Dependents | Form::Impact, _) => impact(a, asked.form, &x),
        (Form::Tests, _) => tests(a, &x),
        (Form::EndpointsOfTable, _) => endpoints(a, asked.access, &x),
        (Form::Tables, _) => tables(a, asked.access, &x),
        (Form::Card, _) => card(a, &x),
        _ => Ok(refused("This question cannot be asked about that.")),
    }
}

// ---------------------------------------------------------------------------
// What every form uses
// ---------------------------------------------------------------------------

/// `` `create_order` (function, orders_api/routes.py:10) ``
pub(super) fn introduced(n: &NodeRec) -> String {
    match n.label {
        Symbol => format!(
            "`{}` ({}, {}:{})",
            display_name(n),
            kind_word(n),
            n.file_path,
            n.start_line
        ),
        _ => format!("`{}` ({})", display_name(n), kind_word(n)),
    }
}

/// Rows with what each is worth, before they are put into groups.
pub(super) type Rated = Vec<(Certainty, Row)>;

/// What is not known about a thing: calls that carry its name, and lines that
/// name it without a link.
#[derive(Default)]
pub(super) struct Unknown {
    pub(super) groups: Vec<Group>,
    calls: usize,
    /// Calls with the name of a member of the class or a symbol of the file.
    members: usize,
    lines: usize,
    /// What is said where there are too many lines to look at each.
    many_lines: Option<String>,
}

impl Unknown {
    pub(super) fn any(&self) -> bool {
        self.calls + self.members + self.lines > 0 || self.many_lines.is_some()
    }

    /// "4 more calls with this name have no known target, and 2 lines name it without a link."
    /// `others`: something is known, and this comes on top.
    pub(super) fn sentence(&self, others: bool) -> String {
        let more = if others { "more " } else { "" };
        let calls = format!(
            "{} with this name {} no known target",
            count_of(self.calls, &format!("{more}call"), &format!("{more}calls")),
            if self.calls == 1 { "has" } else { "have" }
        );
        let lines = format!(
            "{} {} it without a link",
            count_of(
                self.lines,
                &format!("{more}line of the source"),
                &format!("{more}lines of the source")
            ),
            if self.lines == 1 { "names" } else { "name" }
        );
        let mut out = match (self.calls, self.lines) {
            (0, 0) => String::new(),
            (_, 0) => format!(" {calls}."),
            (0, _) => format!(" {lines}."),
            _ => format!(" {calls}, and {lines}."),
        };
        out.extend(self.many_lines.as_deref());
        if self.members > 0 {
            out.push_str(&format!(
                " {} the name of something inside it and {} no known target.",
                count_of(self.members, "call has", "calls have"),
                if self.members == 1 { "has" } else { "have" }
            ));
        }
        out
    }
}

impl Asking<'_> {
    /// Everything that may be a use of `x` and is not a link of the graph.
    pub(super) fn unknown_uses(
        &mut self,
        x: &Subject,
        known: &HashSet<String>,
        keep: impl Fn(&Row, bool) -> bool,
    ) -> Result<Unknown> {
        let mut out = Unknown::default();
        let prose = matches!(x.node.kind.as_str(), kind::SECTION | kind::DOCUMENT);
        if !matches!(x.node.label, Symbol | File) || prose {
            return Ok(out);
        }
        // A test asks about its own callers only, so what is kept can differ.
        let rows = |a: &mut Self, of: &[NodeRec]| -> Result<(Vec<Loose>, Vec<Row>)> {
            let loose = a.loose_calls(of, known, true)?;
            let is_test: HashMap<&str, bool> = loose.iter().map(|l| (l.from.id.as_str(), l.from.is_test)).collect();
            let rows = a
                .loose_rows(&loose)
                .into_iter()
                .filter(|r| keep(r, is_test.get(r.id.as_str()).copied().unwrap_or(false)))
                .collect();
            Ok((loose, rows))
        };
        let name = &x.node.name;
        let own = x.node.label == Symbol;
        let mut loose = Vec::new();
        if own {
            let (found, calls) = rows(self, std::slice::from_ref(&x.node))?;
            loose = found;
            out.calls = calls.len();
            out.groups.push(self.group(
                &format!("Calls with the name `{name}`, target not known"),
                Certainty::Unknown,
                calls,
            ));
        }
        // What is inside a class or a file is used through its own name. A name
        // like `get` says nothing: it is counted, not listed.
        let special = |n: &NodeRec| n.name.starts_with("__") || n.name == *name || n.kind == kind::MODULE;
        let (common, members): (Vec<NodeRec>, Vec<NodeRec>) = x
            .parts
            .iter()
            .filter(|p| p.id != x.node.id && p.label == Symbol && !special(p))
            .cloned()
            .partition(|p| is_common(&p.file_path, &p.name));
        if !members.is_empty() {
            let (found, mut calls) = rows(self, &members)?;
            out.members = calls.len();
            // The rare names first: they are the likeliest to be this one.
            let mut often: HashMap<(&str, i64), usize> = HashMap::new();
            let mut of_name: HashMap<&str, usize> = HashMap::new();
            for l in &found {
                *of_name.entry(&l.name).or_default() += 1;
            }
            for l in &found {
                often.insert((&l.path, l.line), of_name.get(l.name.as_str()).copied().unwrap_or(0));
            }
            calls.sort_by_key(|r| often.get(&(r.path.as_str(), r.line)).copied().unwrap_or(0));
            out.groups.push(self.group(
                "Calls with the name of something inside it, target not known",
                Certainty::Unknown,
                calls,
            ));
        }
        let mut common: BTreeSet<String> = common.iter().map(|p| p.name.clone()).collect();
        if own && is_common(&x.node.file_path, name) {
            common.insert(name.clone());
        }
        if !common.is_empty() {
            self.note(format!(
                "Calls to {} on an object of unknown type are not linked: the name is too common.",
                named(common, HEADLINE_NAMES)
            ));
        }
        self.language_note(&x.node);
        let lines = if own {
            self.unlinked_lines(&x.node, Some(&loose))?
        } else {
            None
        };
        if let Some(lines) = lines {
            out.many_lines = lines.not_told_apart();
            for (other, line) in &lines.known_as {
                let is_said = format!("`{other}` is another name of ");
                // It is when that name was asked for.
                if !self.notes.iter().any(|note| note.starts_with(&is_said)) {
                    let places = vec![format!("{}:{line}", x.node.file_path)];
                    let node = x.node.clone();
                    self.note(second_names::told(other, &[SecondName { node, places }]));
                }
            }
            let ids = lines.rows.iter().map(|r| r.id.clone()).filter(|id| !id.is_empty());
            let nodes = self.nodes(ids)?;
            let rows: Vec<Row> = lines
                .rows
                .into_iter()
                .filter(|r| {
                    let test = nodes.get(&r.id).is_some_and(|n| n.is_test);
                    keep(r, test)
                })
                .collect();
            out.lines = rows.len();
            out.groups.push(self.group(
                &format!("Lines that name `{name}` without a link"),
                Certainty::Unknown,
                rows,
            ));
        }
        out.groups.retain(|g| !g.rows.is_empty());
        Ok(out)
    }

    /// A row per edge between the starts and something else.
    pub(super) fn edge_rows(
        &self,
        edges: &[EdgeRec],
        nodes: &HashMap<String, NodeRec>,
        far: impl Fn(&EdgeRec) -> String,
    ) -> Vec<(Certainty, Row)> {
        edges
            .iter()
            .filter_map(|e| {
                let about = nodes.get(&far(e))?;
                Some((Certainty::of(e), edge_row(e, about, nodes)))
            })
            .collect()
    }
}

/// `At least 3 callers`, or `3 callers` when there is nothing unknown.
pub(super) fn at_least(n: usize, one: &str, many: &str, open: bool) -> String {
    if open {
        format!("at least {}", count_of(n, one, many))
    } else {
        count_of(n, one, many)
    }
}

/// The things a headline counts and names, each once, by its id: one with a
/// certain row is certain, whatever else is listed about it. They stand here as
/// they are written in a sentence, so the length of a list is the number of
/// things in it.
#[derive(Default)]
pub(super) struct Told {
    pub certain: Vec<String>,
    pub maybe: Vec<String>,
    /// What those rest on that may be.
    pub why: Guess,
}

impl Told {
    pub(super) fn len(&self) -> usize {
        self.certain.len() + self.maybe.len()
    }
}

/// What `rows` are about, for a sentence about `subject`.
pub(super) fn told(rows: &[(Certainty, Row)], nodes: &HashMap<String, NodeRec>, subject: &NodeRec) -> Told {
    let mut place: HashMap<&str, usize> = HashMap::new();
    let mut things: Vec<(&NodeRec, bool)> = Vec::new();
    for (certainty, r) in rows {
        let Some(n) = nodes.get(&r.id) else { continue };
        let i = *place.entry(&r.id).or_insert_with(|| {
            things.push((n, false));
            things.len() - 1
        });
        things[i].1 |= *certainty == Certainty::Certain;
    }
    let all: Vec<&NodeRec> = things.iter().map(|(n, _)| *n).collect();
    let is_guess = |r: &Row| place.get(r.id.as_str()).is_some_and(|i| !things[*i].1);
    let mut out = Told {
        why: Guess::of_rows(rows.iter().filter(|(_, r)| is_guess(r))),
        ..Told::default()
    };
    for (name, (_, certain)) in told_apart(&all, subject).into_iter().zip(&things) {
        if *certain {
            out.certain.push(name);
        } else {
            out.maybe.push(name);
        }
    }
    out
}

/// The names of `things` as a sentence writes them. Where two of them (or one
/// of them and `subject`) have one name, each gets its file, and its line when
/// the file is the same as well.
pub(super) fn told_apart(things: &[&NodeRec], subject: &NodeRec) -> Vec<String> {
    let mut of_name: BTreeMap<String, Vec<&NodeRec>> = BTreeMap::new();
    for n in things.iter().copied().chain([subject]) {
        let same = of_name.entry(display_name(n)).or_default();
        if !same.iter().any(|s| s.id == n.id) {
            same.push(n);
        }
    }
    things
        .iter()
        .map(|n| {
            let name = display_name(n);
            let same = of_name.get(&name).map(Vec::as_slice).unwrap_or_default();
            if same.len() < 2 {
                format!("`{name}`")
            } else if n.file_path.is_empty() || n.file_path == name {
                format!("`{name}` ({})", kind_word(n))
            } else if same.iter().filter(|s| s.file_path == n.file_path).count() < 2 {
                format!("`{name}` ({})", n.file_path)
            } else {
                format!("`{name}` ({}:{})", n.file_path, n.start_line)
            }
        })
        .collect()
}

/// The sentence for what is certain and what may be: "`x` has at least 3
/// callers: ... 2 more may be: ...".
pub(super) fn verdict(subject: &str, (one, many): (&str, &str), found: &Told, open: bool, nothing: &str) -> String {
    let certain = first_of(&found.certain, HEADLINE_NAMES);
    let maybe = first_of(&found.maybe, HEADLINE_NAMES);
    match (found.certain.len(), found.maybe.len()) {
        (0, 0) => format!("The graph knows no {nothing} {subject}."),
        (0, m) => format!(
            "The graph knows no certain {nothing} {subject}. {} may be{}: {maybe}.",
            count_of(m, one, many),
            found.why.aside()
        ),
        (c, 0) => format!("{subject} has {}: {certain}.", at_least(c, one, many, open)),
        (c, m) => format!(
            "{subject} has {}: {certain}. {}{}: {maybe}.",
            at_least(c, one, many, true),
            count_of(m, "more may be one", "more may be"),
            found.why.aside()
        ),
    }
}

/// A row for a derived fact seen from its far end: the call itself for one
/// step, the far end with its chain for more.
pub(super) fn derived_row(
    f: &Derived,
    far: &NodeRec,
    nodes: &HashMap<String, NodeRec>,
    text: impl Fn(usize) -> String,
) -> Row {
    match f.premises.as_slice() {
        [only] => edge_row(only, far, nodes),
        more => chain_row(text(more.len()), far, f, nodes),
    }
}

pub(super) fn facts_nodes(a: &Asking, facts: &[Derived]) -> Result<HashMap<String, NodeRec>> {
    a.nodes(facts.iter().flat_map(|f| {
        f.nodes()
            .unwrap_or_default()
            .into_iter()
            .map(str::to_string)
            .collect::<Vec<_>>()
    }))
}

/// The name of the node before the last one of a chain: what it goes through.
pub(super) fn passing(f: &Derived, nodes: &HashMap<String, NodeRec>, from_end: bool) -> String {
    let ids = f.nodes().unwrap_or_default();
    let at = if from_end { ids.len().checked_sub(2) } else { Some(1) };
    at.and_then(|i| ids.get(i))
        .and_then(|id| nodes.get(*id))
        .map(display_name)
        .unwrap_or_default()
}

/// The fewest steps first, then by place.
pub(super) fn nearest_first(rows: &mut [(Certainty, Row)]) {
    rows.sort_by(|(_, a), (_, b)| {
        (a.chain.len(), &a.path, a.line, &a.name).cmp(&(b.chain.len(), &b.path, b.line, &b.name))
    });
}

/// `a`, `a and b`, `a, b and c` for parts of a sentence.
pub(crate) fn in_words(parts: &[String]) -> String {
    match parts {
        [] => String::new(),
        [one] => one.clone(),
        [first @ .., last] => format!("{} and {last}", first.join(", ")),
    }
}

pub(super) fn capital(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(c) => c.to_uppercase().collect::<String>() + chars.as_str(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_things_of_one_name_are_two_and_get_their_place() {
        let node = |id: &str, name: &str, path: &str, line: i64| NodeRec {
            file_path: path.into(),
            start_line: line,
            ..NodeRec::bare(id, Symbol, name, name, kind::FUNCTION)
        };
        let nodes: HashMap<String, NodeRec> = [
            node("1", "save", "a.py", 1),
            node("2", "save", "b.py", 1),
            node("3", "save", "b.py", 9),
            node("4", "load", "b.py", 3),
            NodeRec::bare("5", DbTable, "load", "load", ""),
        ]
        .into_iter()
        .map(|n| (n.id.clone(), n))
        .collect();
        let row = |certainty: Certainty, id: &str| {
            let id = id.to_string();
            (certainty, Row { id, ..Row::default() })
        };
        let rows = [
            row(Certainty::Maybe, "1"),
            row(Certainty::Certain, "2"),
            row(Certainty::Certain, "1"),
            row(Certainty::Maybe, "3"),
            row(Certainty::Certain, "4"),
        ];
        let found = told(&rows, &nodes, &nodes["5"]);
        assert_eq!(found.certain, ["`save` (a.py)", "`save` (b.py:1)", "`load` (b.py)"]);
        assert_eq!(found.maybe, ["`save` (b.py:9)"]);
        assert_eq!(
            verdict("`x`", ("caller", "callers"), &found, false, "caller of"),
            "`x` has at least 3 callers: `save` (a.py), `save` (b.py:1) and `load` (b.py). 1 more may be one, matched \
             by name only: `save` (b.py:9)."
        );
        // Alone, a name needs no place.
        assert_eq!(told(&rows[4..], &nodes, &nodes["1"]).certain, ["`load`"]);
    }
}
