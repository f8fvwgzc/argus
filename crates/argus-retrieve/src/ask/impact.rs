//! What is affected when a thing changes.

use super::answers::*;
use super::data::{late_queries, LATE};
use super::forms::{Access, Form};
use super::guess::Guess;
use super::uses::without_a_user;
use super::{candidate, count_of, holds_members, Answer, Asking, Row, Subject};
use crate::may_run::{calls_of_bases, calls_of_constructors};
use crate::names::display_name;
use crate::ontology::{Certainty, Derived, Given, Rule};
use anyhow::Result;
use argus_core::{EdgeType, NodeLabel, NodeRec};
use std::collections::{HashMap, HashSet};
use NodeLabel::{ApiEndpoint, DbTable, File, Queue, Service, Symbol};

pub(super) fn impact(a: &mut Asking, form: Form, x: &Subject) -> Result<Answer> {
    let own: HashSet<String> = x.ids().into_iter().collect();
    let found = a.derive(Rule::Affects, &x.ids(), Given::From, &a.bounds(Rule::Affects))?;
    let nodes = facts_nodes(a, &found.facts)?;
    let mut direct = Vec::new();
    let mut further = Vec::new();
    let mut tests = Vec::new();
    let (mut endpoints, mut stores) = (Vec::new(), Vec::new());
    let mut services = Vec::new();
    let mut files = Vec::new();
    let mut data = Vec::new();
    let mut affected: Vec<NodeRec> = Vec::new();
    let helpers = helpers_on_the_way(&found.facts, &nodes);
    let mut left_out = 0;
    for f in &found.facts {
        let Some(far) = nodes.get(&f.to).filter(|_| !own.contains(&f.to)) else {
            continue;
        };
        let row = derived_row(f, far, &nodes, |steps| {
            format!(
                "{} is affected in {steps} steps, through {}",
                display_name(far),
                passing(f, &nodes, true)
            )
        });
        let entry = (f.certainty, row);
        match far.label {
            _ if through_data(f) => data.push(entry),
            Symbol if helpers.contains(far.id.as_str()) => left_out += 1,
            Symbol if far.is_test => tests.push(entry),
            Symbol if f.premises.len() == 1 => direct.push(entry),
            Symbol => further.push(entry),
            ApiEndpoint => endpoints.push(entry),
            DbTable | Queue => stores.push(entry),
            Service => services.push(entry),
            File => files.push(entry),
            NodeLabel::Repository => {}
        }
        if far.label == Symbol && !through_data(f) {
            affected.push(far.clone());
        }
    }
    // `Cart(items)` names the class and runs its constructor. Who makes an object is told,
    // and not what depends on that in turn.
    let made = calls_of_constructors(a.store, std::slice::from_ref(&x.node))?;
    let makers = a.nodes(made.iter().flat_map(|e| [e.from.clone(), e.to.clone()]))?;
    for (certainty, row) in a.edge_rows(&made, &makers, |e| e.from.clone()) {
        let maker = &makers[&row.id];
        if affected.iter().all(|n| n.id != maker.id) {
            affected.push(maker.clone());
            let list = if maker.is_test { &mut tests } else { &mut direct };
            list.push((certainty, row));
        }
    }
    for list in [
        &mut further,
        &mut tests,
        &mut endpoints,
        &mut stores,
        &mut services,
        &mut files,
        &mut data,
    ] {
        nearest_first(list);
    }
    let mut known: HashSet<String> = affected.iter().map(|n| n.id.clone()).collect();
    known.extend(own.iter().cloned());
    let unknown = a.unknown_uses(x, &known, |_, _| true)?;
    // One step on, the same is true of everything that is affected.
    let onward = a.loose_calls(&affected, &known, false)?;
    a.note_helpers(left_out);
    if !onward.is_empty() {
        a.note(format!(
            "{} the name of something that is affected and {} no known target; what depends on {} may be missing.",
            count_of(onward.len(), "more call carries", "more calls carry"),
            if onward.len() == 1 { "has" } else { "have" },
            if onward.len() == 1 { "it" } else { "them" }
        ));
    }
    let siblings = a.same_method(&x.node, false)?;
    let mut rows = Vec::new();
    for n in siblings.into_iter().chain(a.same_method(&x.node, true)?) {
        rows.push(Row {
            text: format!("{} is the same method of a related type", display_name(&n)),
            name: candidate(&n).name,
            path: n.file_path.clone(),
            line: n.start_line,
            end_line: n.end_line,
            via: "same method".into(),
            chain: Vec::new(),
            id: n.id,
        });
    }
    let mut near: HashSet<String> = direct.iter().map(|(_, r)| r.id.clone()).collect();
    near.extend(own.iter().cloned());
    let (through_bases, may_run) = a.through_bases(x, calls_of_bases(a.store, &x.parts)?, &near)?;
    let mut groups = a.groups("Depends on it directly", direct.clone());
    groups.push(through_bases);
    groups.extend(a.groups("Depends on it further away", further.clone()));
    groups.push(a.group(
        "The same method in types that extend or implement this one, or that it extends",
        Certainty::Maybe,
        rows,
    ));
    groups.extend(a.groups("Files that import it", files.clone()));
    groups.extend(a.groups("Endpoints", endpoints.clone()));
    groups.extend(a.groups("Tables and queues", stores.clone()));
    groups.extend(a.groups("Services", services.clone()));
    groups.extend(a.groups("Tests to run", tests.clone()));
    groups.extend(a.groups(
        "Reads a table, or takes a message, that is written on the way",
        data.clone(),
    ));
    groups.extend(unknown.groups.iter().cloned());
    // A table is used by more than what is linked to it.
    let mut lines = 0;
    let mut many_lines = None;
    let mut late = Vec::new();
    if x.node.label == DbTable {
        let users: HashSet<String> = found
            .facts
            .iter()
            .filter(|f| f.premises.len() == 1)
            .map(|f| f.to.clone())
            .collect();
        if let Some(naming) = a.unlinked_table_lines(&x.node, &users)? {
            many_lines = naming.not_told_apart();
            lines = naming.rows.len();
            late = naming.late_for(Access::Any);
            groups.push(a.group(
                "Lines that name the table without a link",
                Certainty::Unknown,
                naming.rows,
            ));
            groups.push(a.group(LATE, Certainty::Unknown, late.clone()));
        }
    }
    let code: Vec<(Certainty, Row)> = direct.iter().chain(&further).cloned().collect();
    let certain = |list: &Rated| list.iter().filter(|(c, _)| *c == Certainty::Certain).count();
    let maybe = |list: &Rated| list.len() - certain(list);
    let left = !onward.is_empty() || !may_run.is_empty() || !made.is_empty();
    let unread = lines > 0 || many_lines.is_some() || !late.is_empty();
    let open = unknown.any() || unread || left || a.stopped || found.stopped.is_some();
    let lists = [&code, &tests, &endpoints, &stores, &services, &files];
    let words = [
        ("place in the code", "places in the code"),
        ("test", "tests"),
        ("endpoint", "endpoints"),
        ("table or queue", "tables and queues"),
        ("service", "services"),
        ("importing file", "importing files"),
    ];
    let parts = |count: &dyn Fn(&Rated) -> usize| -> Vec<String> {
        lists
            .iter()
            .zip(words)
            .filter(|(l, _)| count(l) > 0)
            .map(|(l, (one, many))| count_of(count(l), one, many))
            .collect()
    };
    let (sure, guess) = (parts(&|l| certain(l)), parts(&|l| maybe(l)));
    let why = Guess::of_rows(lists.into_iter().flatten()).aside();
    let mut headline = match (sure.is_empty(), guess.is_empty()) {
        (true, true) => without_a_user(&x.node, &may_run)
            .unwrap_or_else(|| format!("The graph knows nothing that depends on {}.", x.name())),
        (true, false) => format!(
            "The graph knows nothing that certainly depends on {}. A change may affect {}{}{why}.",
            x.name(),
            if open { "at least " } else { "" },
            in_words(&guess)
        ),
        (false, none) => format!(
            "A change of {} affects {}{}.{}",
            x.name(),
            if open || !none { "at least " } else { "" },
            in_words(&sure),
            if none {
                String::new()
            } else {
                format!(" It may also affect {}{why}.", in_words(&guess))
            }
        ),
    };
    if !data.is_empty() {
        headline.push_str(&format!(
            " {} that is written on the way{}.",
            count_of(
                data.len(),
                "more place reads a table or takes a message",
                "more places read a table or take a message"
            ),
            match (maybe(&data), data.len(), Guess::of_rows(&data).words()) {
                (0, ..) => String::new(),
                (n, all, why) if n == all => format!(", {why}"),
                (n, _, why) => format!(", {} {why}", count_of(n, "of them", "of them")),
            }
        ));
    }
    if lines > 0 {
        headline.push_str(&format!(
            " {} the table without a link.",
            count_of(lines, "line of the source names", "lines of the source name")
        ));
    }
    headline.extend(many_lines);
    if !late.is_empty() {
        headline.push_str(&format!(" {} and may mean this one.", late_queries(late.len())));
    }
    headline.push_str(&may_run);
    headline.push_str(&unknown.sentence(!sure.is_empty() || !guess.is_empty()));
    headline.push_str(&a.note_outside_callers(&x.node, open || !sure.is_empty() || !guess.is_empty())?);
    if x.node.label == Symbol && !holds_members(&x.node) {
        let inside = format!("{}.", x.node.qualified_name);
        if a.store
            .symbols_of_file(&x.node.file_path)?
            .iter()
            .any(|n| n.qualified_name.starts_with(&inside))
        {
            a.note("Functions are defined inside it; what depends on those is not listed here.");
        }
    }
    a.finish(
        form,
        format!("What a change of {} affects", introduced(&x.node)),
        headline,
        groups,
    )
}

/// Test code that only serves other test code: a test comes after it on a way from what
/// changes. It is not a test to run. What stands before a queue does not serve the test that
/// takes the message.
pub(super) fn helpers_on_the_way<'f>(facts: &'f [Derived], nodes: &HashMap<String, NodeRec>) -> HashSet<&'f str> {
    let is_test = |id: &str| nodes.get(id).is_some_and(|n| n.is_test);
    facts
        .iter()
        .filter(|f| is_test(&f.to))
        .flat_map(|f| {
            let ids = f.nodes().unwrap_or_default();
            let last = ids.len().saturating_sub(1);
            let queue = f.premises.iter().rposition(|e| e.edge_type == EdgeType::Consumes);
            let behind = queue.map_or(0, |at| at + 1);
            ids.into_iter().take(last).skip(behind).collect::<Vec<_>>()
        })
        .filter(|id| is_test(id))
        .collect()
}

/// True when a fact goes through data: something on the way writes a table or a
/// queue, and the next one reads it. Whether a change shows there depends on
/// what is written.
pub(super) fn through_data(f: &Derived) -> bool {
    f.premises.windows(2).any(|two| {
        matches!(two[0].edge_type, EdgeType::WritesTo | EdgeType::Publishes)
            && matches!(two[1].edge_type, EdgeType::ReadsFrom | EdgeType::Consumes)
            && two[0].to == two[1].to
    })
}
