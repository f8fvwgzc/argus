//! One way from a thing to another.

use super::answers::*;
use super::forms::{Asked, Form, Name};
use super::links::Loose;
use super::{count_of, edge_row, first_of, refused, steps, Answer, Asking, Group, Meant, Row};
use crate::ontology::{Certainty, Given, Rule};
use anyhow::Result;
use argus_core::{NodeLabel, NodeRec};
use std::collections::HashSet;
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
    let found = a.derive(Rule::FlowsTo, &from.ids(), Given::From, &a.bounds(Rule::FlowsTo))?;
    let nodes = facts_nodes(a, &found.facts)?;
    let best = found
        .facts
        .iter()
        .filter(|f| goal.contains(&f.to))
        .min_by_key(|f| (f.certainty, f.premises.len(), f.to.clone()));
    if let Some(f) = best {
        let chain = steps(f, &nodes);
        let ids = f.nodes().unwrap_or_default();
        let mut rows: Vec<Row> = Vec::new();
        for (i, e) in f.premises.iter().enumerate() {
            let next = ids.get(i + 1).and_then(|id| nodes.get(*id));
            let Some(next) = next else { continue };
            let mut row = edge_row(e, next, &nodes);
            row.text = format!("{}. {}", i + 1, row.text);
            if Certainty::of(e) != Certainty::Certain {
                row.text.push_str(" (matched by name only)");
            }
            rows.push(row);
        }
        if let Some(last) = rows.last_mut() {
            last.chain = chain;
        }
        let guesses = f
            .premises
            .iter()
            .filter(|e| Certainty::of(e) != Certainty::Certain)
            .count();
        let headline = format!(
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
            match guesses {
                0 => String::new(),
                1 => " One of the steps was matched by name only.".to_string(),
                n => format!(
                    " {} matched by name only.",
                    count_of(n, "of the steps was", "of the steps were")
                ),
            }
        );
        a.note("This is one shortest way; there may be others. A way without guesses comes before a shorter one with them.");
        // The rows are the steps in order: the group is not cut.
        let group = Group {
            title: "The way, step by step".into(),
            certainty: f.certainty,
            rows,
            more: 0,
        };
        return a.finish(Form::Path, understood, headline, vec![group]);
    }
    // No way: where it may go on, over calls that have no known target.
    let mut walked: HashSet<String> = found.facts.iter().map(|f| f.to.clone()).collect();
    walked.extend(from.ids());
    let behind = a.derive(Rule::FlowsTo, &to.ids(), Given::To, &a.bounds(Rule::FlowsTo))?;
    let mut leads: Vec<NodeRec> = to.parts.clone();
    leads.extend(facts_nodes(a, &behind.facts)?.into_values());
    leads.sort_by(|a, b| a.id.cmp(&b.id));
    leads.dedup_by(|a, b| a.id == b.id);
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
