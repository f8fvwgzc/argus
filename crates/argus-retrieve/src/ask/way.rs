//! One way from a thing to another.

use super::answers::*;
use super::forms::{Asked, Form, Name};
use super::guess::Guess;
use super::links::Loose;
use super::uses::fits;
use super::{count_of, edge_row, first_of, number, refused, steps, Answer, Asking, Group, Meant, Row, Subject};
use crate::may_run::{calls_of_bases, may_run, same_methods, MAY_RUN};
use crate::names::display_name;
use crate::ontology::{Certainty, Derived, Given, Rule};
use anyhow::Result;
use argus_core::{kind, EdgeRec, NodeLabel, NodeRec};
use std::collections::{HashMap, HashSet};
use NodeLabel::{ApiEndpoint, DbTable, File, Queue, Symbol};

pub(super) fn path(a: &mut Asking, asked: &Asked) -> Result<Answer> {
    const ENDS: &[NodeLabel] = &[Symbol, ApiEndpoint, Queue, DbTable, File];
    let [from, to] = asked.names.as_slice() else {
        return Ok(refused("This form needs two names: from where and to where."));
    };
    let mut ends = Vec::new();
    for (i, name) in [from, to].into_iter().enumerate() {
        match a.meant(name, i, ENDS)? {
            Meant::One(x) => ends.push(x),
            Meant::Instead(mut other) => {
                if let Answer::Given(choice) = &mut other {
                    choice.form = Form::Path;
                    choice.notes.push(a.both_ids([from, to], ENDS)?);
                }
                return Ok(other);
            }
        }
    }
    let (to, from) = (ends.remove(1), ends.remove(0));
    let goal: HashSet<String> = to.ids().into_iter().collect();
    let understood = format!("How {} reaches {}", introduced(&from.node), introduced(&to.node));
    if from.node.id == to.node.id {
        return Ok(refused("Both names stand for the same thing."));
    }
    if to.node.kind == kind::CONSTANT {
        return Ok(refused(format!(
            "{} is a constant: it does not run, so no way leads to it. Ask who uses it.",
            to.name()
        )));
    }
    let found = a.derive(Rule::FlowsTo, &from.ids(), Given::From, &a.bounds(Rule::FlowsTo))?;
    let best = found
        .facts
        .iter()
        .filter(|f| goal.contains(&f.to))
        .min_by_key(|f| (f.certainty, f.premises.len(), f.to.clone()));
    if let Some(f) = best {
        return told_way(a, &from, &to, f, understood);
    }
    // No way: where it may go on, over calls that have no known target.
    let mut walked: HashSet<String> = found.facts.iter().map(|f| f.to.clone()).collect();
    walked.extend(from.ids());
    let behind = a.derive(Rule::FlowsTo, &to.ids(), Given::To, &a.bounds(Rule::FlowsTo))?;
    let mut leads: Vec<NodeRec> = to.parts.clone();
    leads.extend(facts_nodes(a, &behind.facts)?.into_values());
    leads.sort_by(|a, b| a.id.cmp(&b.id));
    leads.dedup_by(|a, b| a.id == b.id);
    if let Some(f) = over_a_base(a, (&from.ids(), &found.facts), (&goal, &behind.facts), &leads)? {
        return told_way(a, &from, &to, &f, understood);
    }
    let gaps: Vec<Loose> = a
        .loose_calls(&leads, &HashSet::new(), false)?
        .into_iter()
        .filter(|l| walked.contains(&l.from.id))
        .collect();
    let back = a
        .derive(Rule::FlowsTo, &to.ids(), Given::From, &a.bounds(Rule::FlowsTo))?
        .facts
        .iter()
        .filter(|f| from.ids().contains(&f.to))
        .map(|f| f.certainty)
        .min();
    let mut headline = format!("The graph knows no way from {} to {}.", from.name(), to.name());
    if !gaps.is_empty() {
        headline.push_str(&format!(
            " {} on the way {} no known target and may lead there.",
            count_of(gaps.len(), "call", "calls"),
            if gaps.len() == 1 { "has" } else { "have" }
        ));
    } else if !found.unresolved.is_empty() {
        a.note(format!(
            "{} on the way {} no known target, but none has the name of something that leads to {}.",
            count_of(found.unresolved.len(), "call", "calls"),
            if found.unresolved.len() == 1 { "has" } else { "have" },
            to.name()
        ));
    }
    if let Some(certainty) = back {
        headline.push_str(&format!(
            " The other way round there is one: {} {} {}.",
            to.name(),
            if certainty == Certainty::Certain {
                "reaches"
            } else {
                "may reach"
            },
            from.name()
        ));
    }
    let rows = a.loose_rows(&gaps);
    let group = a.group("Calls that may lead there, target not known", Certainty::Unknown, rows);
    a.note("Calls, requests to an endpoint, messages on a queue and uses of a table are followed; a function that is only passed on is not.");
    a.finish(Form::Path, understood, headline, vec![group])
}

/// The answer that is this way.
fn told_way(a: &mut Asking, from: &Subject, to: &Subject, f: &Derived, understood: String) -> Result<Answer> {
    let nodes = facts_nodes(a, std::slice::from_ref(f))?;
    let ids = f.nodes().unwrap_or_default();
    let is_guess = |e: &EdgeRec| Certainty::of(e) == Certainty::Maybe;
    let mut rows: Vec<Row> = Vec::new();
    for (i, e) in f.premises.iter().enumerate() {
        let next = ids.get(i + 1).and_then(|id| nodes.get(*id));
        let Some(next) = next else { continue };
        let mut row = edge_row(e, next, &nodes);
        row.text = format!("{}. {}", i + 1, row.text);
        if is_guess(e) {
            row.text.push_str(&format!(" ({})", Guess::of(e).words()));
        }
        rows.push(row);
    }
    if let Some(last) = rows.last_mut() {
        last.chain = steps(f, &nodes);
    }
    let mut headline = format!(
        "{} {} {} in {}{}.{}",
        from.name(),
        if f.certainty == Certainty::Certain {
            "reaches"
        } else {
            "may reach"
        },
        to.name(),
        count_of(f.premises.len(), "step", "steps"),
        if f.premises.len() > 1 {
            let between: Vec<&NodeRec> = ids[1..ids.len() - 1].iter().filter_map(|id| nodes.get(*id)).collect();
            format!(", through {}", first_of(&told_apart(&between, &from.node), 6))
        } else {
            String::new()
        },
        guessed_steps(f.premises.iter().filter(|e| is_guess(e)).map(Guess::of).collect())
    );
    let mut title = "The way, step by step".to_string();
    let open = f.premises.iter().find(|e| e.method == MAY_RUN);
    if let Some((named, runs)) = open.and_then(|e| nodes.get(&e.from).zip(nodes.get(&e.to))) {
        let (call, one) = (display_name(named), display_name(runs));
        title.push_str(", if that one runs");
        let choices = a.same_method(named, false)?;
        let is_one_of_them = choices.iter().any(|m| m.id == runs.id);
        if !is_one_of_them {
            a.note(fits("The class", &[named]));
        }
        let choices = choices.iter().filter(|m| runs.is_test || !m.is_test).count();
        headline.push_str(&match choices {
            n if n > 1 && is_one_of_them => format!(
                " A call of `{call}` may run any of {} methods, and `{one}` is one of them.",
                number(n)
            ),
            _ => format!(" A call of `{call}` may run `{one}`."),
        });
    }
    a.note(
        "This is one shortest way; there may be others. A way without guesses comes before a shorter one with them.",
    );
    // The rows are the steps in order: the group is not cut.
    let group = Group {
        title,
        certainty: f.certainty,
        rows,
        more: 0,
    };
    a.finish(Form::Path, understood, headline, vec![group])
}

/// ` One of the steps was matched by name only.`
fn guessed_steps(guesses: Vec<Guess>) -> String {
    let why = Guess::of_all(guesses.iter().copied());
    let steps = match guesses.len() {
        0 => return String::new(),
        1 => "One of the steps".to_string(),
        n => format!("{} of the steps", number(n)),
    };
    let one = guesses.len() == 1;
    match why {
        Guess::Name | Guess::Path => format!(" {steps} {} {}.", if one { "was" } else { "were" }, why.words()),
        Guess::Base => format!(" {steps} {} {}.", if one { "goes" } else { "go" }, why.words()),
        Guess::Route | Guess::Other => format!(" {steps} {} not certain.", if one { "is" } else { "are" }),
    }
}

/// The best way over one call of a method of a base type or an interface that may run the
/// same method of a type below. It is no fact: the graph has no edge for that step.
/// `before` are the starts and what is known to run after them, `behind` the goal and what
/// is known to lead there, from one of `leads`.
fn over_a_base(
    a: &Asking,
    (starts, before): (&[String], &[Derived]),
    (goal, behind): (&HashSet<String>, &[Derived]),
    leads: &[NodeRec],
) -> Result<Option<Derived>> {
    let before: HashMap<&str, &Derived> = before.iter().map(|f| (f.to.as_str(), f)).collect();
    let behind: HashMap<&str, &Derived> = behind.iter().map(|f| (f.from.as_str(), f)).collect();
    // The method that runs, the one of the base type, and its call. A start can be that one.
    let mut open: Vec<(String, String, Option<EdgeRec>)> = Vec::new();
    for (runs, call) in calls_of_bases(a.store, leads)? {
        if starts.contains(&call.from) || before.contains_key(call.from.as_str()) {
            open.push((runs, call.to.clone(), Some(call)));
        }
    }
    for (runs, bases) in same_methods(a.store, leads, true)? {
        let own = bases.into_iter().filter(|m| starts.contains(&m.id));
        open.extend(own.map(|m| (runs.clone(), m.id, None)));
    }
    let leads: HashMap<&str, &NodeRec> = leads.iter().map(|n| (n.id.as_str(), n)).collect();
    let mut ways = Vec::new();
    for (runs, named, call) in open {
        let Some(node) = leads.get(runs.as_str()) else {
            continue;
        };
        let from = call.as_ref().map_or(&named, |call| &call.from);
        let first = before.get(from.as_str()).filter(|_| !starts.contains(from));
        let last = behind.get(runs.as_str()).filter(|_| !goal.contains(&runs));
        let mut premises = first.map_or(Vec::new(), |f| f.premises.clone());
        let (from, to) = (
            first.map_or(from, |f| &f.from).clone(),
            last.map_or(&runs, |f| &f.to).clone(),
        );
        let known = [first, last].into_iter().flatten().map(|f| f.certainty);
        let sure = known.chain(call.as_ref().map(Certainty::of)).max();
        premises.extend(call);
        premises.push(may_run(&named, node));
        premises.extend(last.map_or(Vec::new(), |f| f.premises.clone()));
        let way = Derived {
            rule: Rule::FlowsTo,
            from,
            to,
            premises,
            by_name: Vec::new(),
            certainty: Certainty::Unknown,
        };
        ways.push(((sure, way.premises.len(), &node.qualified_name, named, runs), way));
    }
    Ok(ways.into_iter().min_by(|a, b| a.0.cmp(&b.0)).map(|(_, way)| way))
}

impl Asking<'_> {
    /// How to send a target for a question with two names: it takes both ids,
    /// so the one of a name that is clear is given here.
    fn both_ids(&self, names: [&Name; 2], labels: &[NodeLabel]) -> Result<String> {
        let mut text = format!(
            "This question has two names, so a target for it is two ids with a comma between them: first the one for \
             `{}`, then the one for `{}`.",
            names[0].text, names[1].text
        );
        for name in names {
            let mut fits = self.meanings_of(name)?;
            fits.retain(|n| labels.contains(&n.label));
            if let [only] = fits.as_slice() {
                text.push_str(&format!(" `{}` has the id `{}`.", name.text, only.id));
            }
        }
        Ok(text)
    }
}
