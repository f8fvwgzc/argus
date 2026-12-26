//! What a service depends on, and what depends on it.

use super::answers::*;
use super::forms::Form;
use super::{count_of, first_of, Answer, Asking, Row, Subject};
use crate::ontology::{Certainty, Given, Rule};
use anyhow::Result;
use argus_core::{kind, Direction, EdgeRec, EdgeType, NodeLabel};
use NodeLabel::ApiEndpoint;

pub(super) fn services(a: &mut Asking, form: Form, x: &Subject, given: Given) -> Result<Answer> {
    let needs = given == Given::From;
    let found = a.derive(Rule::DependsOn, &x.ids(), given, &a.bounds(Rule::DependsOn))?;
    let nodes = facts_nodes(a, &found.facts)?;
    let mut direct = Vec::new();
    let mut further = Vec::new();
    for f in &found.facts {
        let far = if needs { &f.to } else { &f.from };
        let Some(n) = nodes.get(far).filter(|n| n.id != x.node.id) else {
            continue;
        };
        let row = derived_row(f, n, &nodes, |steps| {
            let through = passing(f, &nodes, needs);
            if needs {
                format!(
                    "{} depends on {} in {steps} steps, through {through}",
                    x.node.name, n.name
                )
            } else {
                format!(
                    "{} depends on {} in {steps} steps, through {through}",
                    n.name, x.node.name
                )
            }
        });
        if let [only] = f.premises.as_slice() {
            let mut row = row;
            if a.is_test_file(&only.evidence_file)? {
                row.text.push_str(" (in test code)");
            }
            direct.push((f.certainty, row));
        } else {
            further.push((f.certainty, row));
        }
    }
    // Requests to an address no endpoint was matched to may go to any service.
    let open: Vec<String> = a
        .store
        .nodes_by_label(ApiEndpoint, 100_000)?
        .into_iter()
        .filter(|n| n.kind == kind::UNRESOLVED)
        .map(|n| n.id)
        .collect();
    let edges = a.store.edges(&open, &[EdgeType::CallsApi], Direction::In)?;
    let from = a.nodes(edges.iter().map(|e| e.from.clone()))?;
    let edges: Vec<EdgeRec> = edges
        .into_iter()
        .filter(|e| {
            from.get(&e.from)
                .is_some_and(|n| (n.service == x.node.name) == needs && !n.service.is_empty())
        })
        .collect();
    let open: Vec<Row> = a
        .edge_rows(&edges, &from, |e| e.from.clone())
        .into_iter()
        .map(|(_, r)| r)
        .collect();
    let all: Vec<(Certainty, Row)> = direct.iter().chain(&further).cloned().collect();
    let Told { certain, maybe, .. } = told(&all, &nodes, &x.node);
    let unsure = !open.is_empty() || a.stopped;
    let list = |n: &[String]| first_of(n, 6);
    let name = x.name();
    let mut headline = match (needs, certain.len(), maybe.len()) {
        (true, 0, 0) => format!("The graph knows no service that {name} depends on."),
        (false, 0, 0) => format!("The graph knows no service that depends on {name}."),
        (true, 0, _) => format!(
            "The graph knows no service that {name} certainly depends on. It may depend on {}, matched by a name, an address or a table only.",
            list(&maybe)
        ),
        (false, 0, _) => format!(
            "The graph knows no service that certainly depends on {name}. {} may, matched by a name, an address or a table only.",
            list(&maybe)
        ),
        (true, c, m) => format!(
            "{name} depends on {}: {}.{}",
            at_least(c, "service", "services", unsure || m > 0),
            list(&certain),
            if m > 0 { format!(" It may also depend on {}, matched by a name, an address or a table only.", list(&maybe)) } else { String::new() }
        ),
        (false, c, m) => format!(
            "{} on {name}: {}.{}",
            capital(&at_least(c, "service depends", "services depend", unsure || m > 0)),
            list(&certain),
            if m > 0 { format!(" {} may too, matched by a name, an address or a table only.", list(&maybe)) } else { String::new() }
        ),
    };
    if !open.is_empty() {
        headline.push_str(&format!(
            " {} an address that no endpoint here was matched to.",
            count_of(open.len(), "request goes to", "requests go to")
        ));
    }
    let title = if needs { "It depends on" } else { "Depends on it" };
    let mut groups = a.groups(title, direct);
    groups.extend(a.groups("Through other services", further));
    groups.push(a.group(
        "Requests to an address without a known endpoint",
        Certainty::Unknown,
        open,
    ));
    a.note(
        "A service depends on another when its code calls, names or imports the other's, sends requests to its \
         endpoints, takes messages it sends, or reads a table it writes. The place is the strongest such link. One that \
         is only started as a command, or only named in a build or configuration file, is not seen.",
    );
    a.finish(
        form,
        if needs {
            format!("What {} depends on", introduced(&x.node))
        } else {
            format!("What depends on {}", introduced(&x.node))
        },
        headline,
        groups,
    )
}

impl Asking<'_> {
    pub(super) fn is_test_file(&self, path: &str) -> Result<bool> {
        Ok(!path.is_empty() && self.store.symbols_of_file(path)?.iter().any(|n| n.is_test))
    }
}
