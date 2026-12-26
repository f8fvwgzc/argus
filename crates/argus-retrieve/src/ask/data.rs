//! Tables and queues: who uses them, and what leads to them.

use super::answers::*;
use super::forms::{Access, Asked, Form};
use super::links::{is_common, is_open, Loose};
use super::{candidate, chain_row, count_of, edge_row, first_of, named, said, steps, Answer, Asking, Row, Subject};
use crate::names::display_name;
use crate::ontology::{relation, Bounds, Certainty, Derived, Given, Rule};
use anyhow::Result;
use argus_core::{fact, kind, Direction, EdgeRec, EdgeType, NodeLabel, NodeRec};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use NodeLabel::{ApiEndpoint, DbTable, Service, Symbol};

// ---------------------------------------------------------------------------
// Who reads or writes a table, who feeds or empties a queue
// ---------------------------------------------------------------------------

pub(super) fn users(a: &mut Asking, asked: &Asked, x: &Subject) -> Result<Answer> {
    let table = x.node.label == DbTable;
    let (read, write) = if table {
        (EdgeType::ReadsFrom, EdgeType::WritesTo)
    } else {
        (EdgeType::Consumes, EdgeType::Publishes)
    };
    let mut edges = a.store.edges(&x.ids(), &[read, write], Direction::In)?;
    fn place(e: &EdgeRec) -> (&str, i64, EdgeType, &str) {
        (&e.evidence_file, e.start_line, e.edge_type, &e.from)
    }
    edges.sort_by(|a, b| {
        place(a)
            .cmp(&place(b))
            .then_with(|| Certainty::of(a).cmp(&Certainty::of(b)))
    });
    // A line that can mean the table of each database is one use.
    edges.dedup_by(|a, b| place(a) == place(b));
    let nodes = a.nodes(edges.iter().flat_map(|e| [e.from.clone(), e.to.clone()]))?;
    let (reads, writes) = (asked.access != Access::Write, asked.access != Access::Read);
    let rows = |t: EdgeType, test: bool| -> Vec<EdgeRec> {
        edges
            .iter()
            .filter(|e| e.edge_type == t && nodes.get(&e.from).is_some_and(|n| n.is_test) == test)
            .cloned()
            .collect()
    };
    let from = |e: &EdgeRec| e.from.clone();
    let mut groups = Vec::new();
    let mut all: Vec<(Certainty, Row)> = Vec::new();
    let mut tests: Vec<(Certainty, Row)> = Vec::new();
    // A model class stands for the table; it neither reads nor writes it. It is
    // stored as a class that does both with one line, the one with the name.
    let models: BTreeSet<String> = edges
        .iter()
        .filter(|e| e.edge_type == read && nodes.get(&e.from).is_some_and(|n| n.kind == kind::CLASS))
        .filter(|e| {
            edges
                .iter()
                .any(|w| w.edge_type == write && w.from == e.from && w.start_line == e.start_line)
        })
        .map(|e| e.from.clone())
        .collect();
    let model_rows: Vec<Row> = models
        .iter()
        .filter_map(|id| nodes.get(id))
        .map(|n| Row {
            text: format!("{} is a model of {}", display_name(n), x.node.name),
            name: candidate(n).name,
            path: n.file_path.clone(),
            line: n.start_line,
            end_line: n.end_line,
            via: "is a model of".into(),
            chain: Vec::new(),
            id: n.id.clone(),
        })
        .collect();
    for (wanted, t, title) in [
        (reads, read, if table { "Reads it" } else { "Takes messages from it" }),
        (writes, write, if table { "Writes it" } else { "Sends messages to it" }),
    ] {
        if !wanted {
            continue;
        }
        let mut found = a.edge_rows(&rows(t, false), &nodes, from);
        found.retain(|(_, r)| !models.contains(&r.id));
        groups.extend(a.groups(title, found.clone()));
        all.extend(found);
        tests.extend(a.edge_rows(&rows(t, true), &nodes, from));
    }
    // A use of the table's model is stored as a guessed read: it may as well write.
    // One that is read at that line in the source is a read and nothing else.
    if table && writes && !reads {
        let listed: HashSet<String> = all.iter().chain(&tests).map(|(_, r)| r.id.clone()).collect();
        let mut guessed: Vec<EdgeRec> = edges
            .iter()
            .filter(|e| e.edge_type == read && Certainty::of(e) == Certainty::Maybe && !listed.contains(&e.from))
            .cloned()
            .collect();
        let readers: Vec<String> = guessed.iter().map(|e| e.from.clone()).collect();
        let said = a.store.facts_of(&readers, fact::DB_READ)?;
        guessed.retain(|e| {
            let mut here = said.iter().filter(|f| f.symbol_id == e.from);
            !here.any(|f| f.file_path == e.evidence_file && f.line == e.start_line)
        });
        let found: Vec<(Certainty, Row)> = a
            .edge_rows(&guessed, &nodes, from)
            .into_iter()
            .map(|(c, r)| {
                let who = nodes.get(&r.id).map(display_name).unwrap_or_default();
                let text = format!("{who} uses the model of {}", x.node.name);
                (
                    c,
                    Row {
                        text,
                        via: "uses the model of".into(),
                        ..r
                    },
                )
            })
            .collect();
        groups.push(a.group(
            "Uses its model; whether it writes was not read from the source",
            Certainty::Maybe,
            found.iter().map(|(_, r)| r.clone()).collect(),
        ));
        all.extend(found);
    }
    tests.retain(|(_, r)| !models.contains(&r.id));
    groups.extend(a.groups("In tests", tests.clone()));
    all.extend(tests);
    groups.push(a.group("Its model", Certainty::Certain, model_rows));
    let users: HashSet<String> = edges.iter().map(|e| e.from.clone()).collect();
    let lines = if table {
        a.unlinked_table_lines(&x.node, &users)?
    } else {
        None
    };
    let mut more = 0;
    let mut many_lines = None;
    let mut late = Vec::new();
    if let Some(lines) = lines {
        more = lines.rows.len();
        many_lines = lines.not_told_apart();
        late = lines.late_for(asked.access);
        groups.push(a.group(
            "Lines that name the table without a link",
            Certainty::Unknown,
            lines.rows,
        ));
    }
    let open = more > 0 || many_lines.is_some() || !late.is_empty() || a.stopped;
    let (one, many, nothing) = match (table, reads, writes) {
        (true, true, false) => ("reader", "readers", "reader of"),
        (true, false, true) => ("writer", "writers", "writer of"),
        (true, ..) => ("user", "users", "use of"),
        (false, true, false) => ("consumer", "consumers", "consumer of"),
        (false, false, true) => ("sender", "senders", "sender to"),
        (false, ..) => ("user", "users", "use of"),
    };
    let mut headline = verdict(&x.name(), (one, many), &told(&all, &nodes, &x.node), open, nothing);
    if more > 0 {
        headline.push_str(&format!(
            " {} it without a link.",
            count_of(more, "more line of the source names", "more lines of the source name")
        ));
    }
    headline.extend(many_lines);
    if !late.is_empty() {
        headline.push_str(&format!(" {} and may mean this one.", late_queries(late.len())));
        groups.push(a.group(LATE, Certainty::Unknown, late));
    }
    a.note(if table {
        TABLES_KNOWN
    } else {
        "A queue is known from the names written in code. A name that is put together when the program runs is not linked."
    });
    let what = match (reads, writes, table) {
        (true, false, true) => "reads",
        (false, true, true) => "writes",
        (_, _, true) => "reads or writes",
        (true, false, false) => "takes messages from",
        (false, true, false) => "sends messages to",
        _ => "uses",
    };
    a.finish(
        asked.form,
        format!("Who {what} {}", introduced(&x.node)),
        headline,
        groups,
    )
}

// ---------------------------------------------------------------------------
// Endpoints and tables
// ---------------------------------------------------------------------------

/// The title of queries that the indexer could not link to a table.
pub(super) const LATE: &str = "Queries that get the name of their table when the program runs";

/// "2 queries get the name of their table when the program runs"
pub(super) fn late_queries(n: usize) -> String {
    format!(
        "{} when the program runs",
        count_of(
            n,
            "query gets the name of its table",
            "queries get the name of their table"
        )
    )
}

/// The edge types to a table that a question is about.
pub(super) fn access_types(access: Access) -> &'static [EdgeType] {
    match access {
        Access::Any => &[EdgeType::ReadsFrom, EdgeType::WritesTo],
        Access::Read => &[EdgeType::ReadsFrom],
        Access::Write => &[EdgeType::WritesTo],
    }
}

pub(super) fn endpoints(a: &mut Asking, access: Access, x: &Subject) -> Result<Answer> {
    let table = x.node.label == DbTable;
    // A table is reached by what reads or writes it; a symbol by what flows to it.
    let (rule, bounds) = if table {
        let without = match access {
            Access::Any => None,
            Access::Read => Some(EdgeType::WritesTo),
            Access::Write => Some(EdgeType::ReadsFrom),
        };
        (
            Rule::Reaches,
            Bounds {
                without,
                ..a.bounds(Rule::Reaches)
            },
        )
    } else {
        (
            Rule::FlowsTo,
            Bounds {
                steps: 8,
                ..a.bounds(Rule::FlowsTo)
            },
        )
    };
    let found = a.derive(rule, &x.ids(), Given::To, &bounds)?;
    let nodes = facts_nodes(a, &found.facts)?;
    let mut rows = Vec::new();
    let mut reached: Vec<NodeRec> = Vec::new();
    for f in &found.facts {
        let Some(from) = nodes.get(&f.from) else { continue };
        match from.label {
            ApiEndpoint => rows.push((f.certainty, endpoint_row(f, from, &nodes))),
            Symbol => reached.push(from.clone()),
            _ => {}
        }
    }
    if !table {
        reached.extend(x.parts.iter().cloned());
    }
    let mut listed: HashSet<String> = rows.iter().map(|(_, r)| r.id.clone()).collect();
    // Code that names the table without a link, and what leads to it.
    let mut lines = 0;
    let mut many_lines = None;
    let mut naming = Vec::new();
    let mut late = Vec::new();
    if table {
        let mut users: HashSet<String> = reached.iter().map(|n| n.id.clone()).collect();
        // A line that only reads is no open question about who writes.
        let linked = a.store.edges(&x.ids(), access_types(Access::Any), Direction::In)?;
        users.extend(linked.into_iter().map(|e| e.from));
        if let Some(found) = a.unlinked_table_lines(&x.node, &users)? {
            lines = found.rows.len();
            many_lines = found.not_told_apart();
            late = found.late_for(access);
            let (rows, behind) = a.endpoints_behind(&found.rows, &x.node, &listed)?;
            listed.extend(rows.iter().map(|r| r.id.clone()));
            naming = rows;
            reached.extend(behind);
        }
    }
    a.note_consumers(&reached)?;
    // A call without a known target that has the name of something on the way
    // may be the missing link of another endpoint.
    let known: HashSet<String> = reached.iter().map(|n| n.id.clone()).collect();
    let loose = a.loose_calls(&reached, &known, false)?;
    let (common, loose): (Vec<Loose>, Vec<Loose>) = loose
        .into_iter()
        .filter(|l| !l.from.is_test)
        .partition(|l| is_common(&l.path, &l.name));
    if !common.is_empty() {
        a.note(format!(
            "{} on an object of unknown type {} not followed: the names are too common.",
            count_of(
                common.len(),
                &format!(
                    "call to {}",
                    named(common.iter().map(|l| l.name.clone()), HEADLINE_NAMES)
                ),
                &format!(
                    "calls to {}",
                    named(common.iter().map(|l| l.name.clone()), HEADLINE_NAMES)
                ),
            ),
            if common.len() == 1 { "was" } else { "were" }
        ));
    }
    let mut may = Vec::new();
    if !loose.is_empty() {
        let ids: BTreeSet<String> = loose.iter().map(|l| l.from.id.clone()).collect();
        let ids: Vec<String> = ids.into_iter().collect();
        let flows = Bounds {
            steps: 6,
            ..a.bounds(Rule::FlowsTo)
        };
        let behind = a.derive(Rule::FlowsTo, &ids, Given::To, &flows)?;
        let more = facts_nodes(a, &behind.facts)?;
        for f in &behind.facts {
            let Some(from) = more
                .get(&f.from)
                .filter(|n| n.label == ApiEndpoint && !listed.contains(&n.id))
            else {
                continue;
            };
            let Some(l) = loose.iter().find(|l| l.from.id == f.to) else {
                continue;
            };
            let mut chain = steps(f, &more);
            chain.push(super::Step {
                text: format!("{} calls {}, target not known", display_name(&l.from), l.name),
                path: l.path.clone(),
                line: l.line,
                certainty: Certainty::Unknown,
                guess: None,
            });
            may.push(Row {
                text: format!(
                    "{}: {} calls {}, target not known",
                    from.name,
                    display_name(&l.from),
                    l.name
                ),
                name: from.name.clone(),
                path: from.file_path.clone(),
                line: from.start_line,
                end_line: from.end_line,
                via: "may reach".into(),
                chain,
                id: from.id.clone(),
            });
        }
        may.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
    }
    let behind: Vec<&NodeRec> = rows.iter().filter_map(|(_, r)| nodes.get(&r.id)).collect();
    let requests = a.open_requests(&behind)?;
    let unread = lines > 0 || many_lines.is_some() || !late.is_empty();
    let open = !may.is_empty() || unread || !requests.is_empty() || a.stopped;
    let Told { certain, maybe, why } = told(&rows, &nodes, &x.node);
    let verb = match (table, access) {
        (true, Access::Read) => "read",
        (true, Access::Write) => "write",
        _ => "use",
    };
    let list = |n: &[String]| first_of(n, HEADLINE_NAMES);
    let mut headline = match (certain.len(), maybe.len()) {
        (0, 0) => format!("The graph knows no endpoint that leads to {}.", x.name()),
        (0, m) => format!(
            "The graph knows no endpoint that certainly leads to {}. {} may, {}: {}.",
            x.name(),
            count_of(m, "endpoint", "endpoints"),
            why.over(),
            list(&maybe)
        ),
        (c, m) => format!(
            "{} {}{} {}: {}.{}",
            capital(&at_least(c, "endpoint", "endpoints", open || m > 0)),
            verb,
            if c == 1 { "s" } else { "" },
            x.name(),
            list(&certain),
            if m > 0 {
                format!(
                    " {}, {}: {}.",
                    count_of(m, "more may", "more may"),
                    why.over(),
                    list(&maybe)
                )
            } else {
                String::new()
            }
        ),
    };
    if lines > 0 {
        headline.push_str(&format!(
            " {} the table without a link{}.",
            count_of(lines, "line of the source names", "lines of the source name"),
            match naming.len() {
                0 => "; ask who reads or writes it to see them".to_string(),
                n => format!(
                    ", and {}",
                    count_of(n, "endpoint leads to one", "endpoints lead to them")
                ),
            }
        ));
    }
    headline.extend(many_lines);
    if !late.is_empty() {
        headline.push_str(&format!(
            " {}; the endpoints that lead to {} are not counted.",
            late_queries(late.len()),
            if late.len() == 1 { "it" } else { "them" }
        ));
    }
    if !requests.is_empty() {
        headline.push_str(&format!(
            " {} to an address that could be one of these endpoints; what sends {} is not counted.",
            count_of(requests.len(), "request goes", "requests go"),
            if requests.len() == 1 { "it" } else { "them" }
        ));
    }
    if !may.is_empty() {
        headline.push_str(&format!(
            " {} a call on the way whose target is not known and may lead there.",
            count_of(may.len(), "more endpoint has", "more endpoints have")
        ));
    }
    let mut groups = a.groups("Endpoints", rows);
    groups.push(a.group(
        "Lead to code that names the table without a link",
        Certainty::Unknown,
        naming,
    ));
    groups.push(a.group(
        "May lead there: a call on the way has no known target",
        Certainty::Unknown,
        may,
    ));
    groups.push(a.group(LATE, Certainty::Unknown, late));
    groups.push(a.group("Requests whose endpoint is not known", Certainty::Unknown, requests));
    if open {
        a.note(
            "One link that is missing in the graph is bridged on each way. An endpoint that is behind two of them is \
             not listed.",
        );
    }
    if table {
        a.note(TABLES_KNOWN);
    }
    a.note(ROUTES_KNOWN);
    a.finish(
        Form::EndpointsOfTable,
        format!("Which endpoints {verb} {}", introduced(&x.node)),
        headline,
        groups,
    )
}

/// Where the graph's tables come from.
pub(super) const TABLES_KNOWN: &str =
    "A table is known from migrations, schema files, model classes and the SQL in code. A name that is put together \
     when the program runs is not linked.";

/// Where the graph's endpoints come from: what the readers of the languages take for a route.
pub(super) const ROUTES_KNOWN: &str =
    "A route is read where code declares it in the way of a framework the readers know: a decorator in Python (as \
     FastAPI and Flask have them) and `urlpatterns` of Django, Express, Fastify, Hono, Koa, Elysia and NestJS in \
     TypeScript and JavaScript, the folders of Next.js and SvelteKit, and the usual web frameworks of Rust, Go, Java, \
     Kotlin and C#. One that is declared in another way is not in the graph.";

impl Asking<'_> {
    /// Says which of `code` is started by a message: the endpoints that lead to
    /// sending one are not followed.
    fn note_consumers(&mut self, code: &[NodeRec]) -> Result<()> {
        let ids: Vec<String> = code.iter().filter(|n| !n.is_test).map(|n| n.id.clone()).collect();
        let edges = self.store.edges(&ids, &[EdgeType::Consumes], Direction::Out)?;
        let queues = self.nodes(edges.into_iter().map(|e| e.to))?;
        if !queues.is_empty() {
            let mut names: Vec<String> = queues.values().map(|n| n.name.clone()).collect();
            names.sort();
            self.note(format!(
                "Code on the way takes messages from {}: {}. An endpoint that only sends such a message is not counted.",
                count_of(names.len(), "queue", "queues"),
                named(names, HEADLINE_NAMES)
            ));
        }
        Ok(())
    }

    /// Says which calls made by `code` were not followed because their names are
    /// too common to be matched on an object of unknown type.
    fn note_common_calls(&mut self, code: &[&NodeRec]) -> Result<()> {
        let ids: Vec<String> = code.iter().map(|n| n.id.clone()).collect();
        let sites = self.store.calls_made_by(&ids, 20_000)?;
        let mut names: BTreeMap<String, BTreeSet<&'static str>> = BTreeMap::new();
        let mut counts: HashMap<(String, &'static str), usize> = HashMap::new();
        for s in &sites {
            if !s.receiver.is_empty() && is_common(&s.file_path, &s.name) {
                let family = super::links::family(&s.file_path);
                names.entry(s.name.clone()).or_default().insert(family);
                *counts.entry((s.name.clone(), family)).or_default() += 1;
            }
        }
        let wanted: Vec<String> = names.keys().cloned().collect();
        let mut here: BTreeMap<String, usize> = BTreeMap::new();
        for n in self.store.symbols_named(&wanted, 20_000)? {
            if matches!(n.kind.as_str(), kind::FUNCTION | kind::METHOD) && !n.is_test {
                if let Some(calls) = counts.remove(&(n.name.clone(), super::links::family(&n.file_path))) {
                    *here.entry(n.name).or_default() += calls;
                }
            }
        }
        let total: usize = here.values().sum();
        if total > 0 {
            self.note(format!(
                "{} on the way to {} may be on an object of this repository and {} not followed: {} too common.",
                count_of(total, "call", "calls"),
                named(here.keys().cloned(), 4),
                if total == 1 { "was" } else { "were" },
                if here.len() == 1 {
                    "the name is"
                } else {
                    "the names are"
                }
            ));
        }
        Ok(())
    }

    /// The endpoints that lead to one of the lines in `lines`, which name
    /// `table` and have no link to it: not a fact about the table, but where to
    /// look. Endpoints in `listed` are left out. With them comes the code on the
    /// way, and the code of the lines.
    pub(super) fn endpoints_behind(
        &mut self,
        lines: &[Row],
        table: &NodeRec,
        listed: &HashSet<String>,
    ) -> Result<(Vec<Row>, Vec<NodeRec>)> {
        let ids: BTreeSet<String> = lines.iter().map(|r| r.id.clone()).filter(|id| !id.is_empty()).collect();
        let ids: Vec<String> = ids.into_iter().collect();
        let bounds = Bounds {
            steps: 6,
            ..self.bounds(Rule::FlowsTo)
        };
        let found = self.derive(Rule::FlowsTo, &ids, Given::To, &bounds)?;
        let nodes = facts_nodes(self, &found.facts)?;
        let mut rows = Vec::new();
        for f in &found.facts {
            let Some(from) = nodes
                .get(&f.from)
                .filter(|n| n.label == ApiEndpoint && !listed.contains(&n.id))
            else {
                continue;
            };
            let Some(line) = lines.iter().find(|r| r.id == f.to) else {
                continue;
            };
            let by = nodes.get(&f.to).map(display_name).unwrap_or_default();
            let mut chain = steps(f, &nodes);
            chain.push(super::Step {
                text: format!("{by} names {}: {}", table.name, line.text),
                path: line.path.clone(),
                line: line.line,
                certainty: Certainty::Unknown,
                guess: None,
            });
            rows.push(Row {
                text: format!("{}: {by} names {}", from.name, table.name),
                name: from.name.clone(),
                path: from.file_path.clone(),
                line: from.start_line,
                end_line: from.end_line,
                via: "may use".into(),
                chain,
                id: from.id.clone(),
            });
        }
        rows.sort_by(|a, b| (&a.name, &a.id).cmp(&(&b.name, &b.id)));
        let mut code: HashMap<String, NodeRec> = self.nodes(ids)?;
        code.extend(nodes);
        let mut code: Vec<NodeRec> = code.into_values().filter(|n| n.label == Symbol && !n.is_test).collect();
        code.sort_by(|a, b| a.id.cmp(&b.id));
        Ok((rows, code))
    }
}

/// The row of an endpoint with the last link on the way. A function handles an
/// endpoint, also where the way goes from the endpoint to the function.
pub(super) fn endpoint_row(f: &Derived, from: &NodeRec, nodes: &HashMap<String, NodeRec>) -> Row {
    let last = f.premises.last().map(|e| said(e, nodes)).unwrap_or_default();
    let text = match f.premises.len() {
        1 => last,
        _ => format!("{}: {last}", from.name),
    };
    Row {
        via: f
            .premises
            .last()
            .map_or("reaches", |e| relation(e.edge_type).verb)
            .to_string(),
        ..chain_row(text, from, f, nodes)
    }
}

/// How a row says that a request went to an address no endpoint was matched to.
const REQUEST_OPEN: &str = "endpoint not known";

pub(super) fn tables(a: &mut Asking, access: Access, x: &Subject) -> Result<Answer> {
    let types = access_types(access);
    let mut rows: Vec<(Certainty, Row)> = Vec::new();
    let mut open: Vec<Row> = Vec::new();
    let mut naming: Vec<Row> = Vec::new();
    let mut late: Vec<Row>;
    let mut nodes: HashMap<String, NodeRec>;
    if x.node.label == Service {
        // The code of the service that touches any table.
        let all: Vec<String> = a
            .store
            .nodes_by_label(DbTable, 100_000)?
            .into_iter()
            .map(|n| n.id)
            .collect();
        let edges = a.store.edges(&all, types, Direction::In)?;
        nodes = a.nodes(edges.iter().flat_map(|e| [e.from.clone(), e.to.clone()]))?;
        let mut seen: HashSet<(String, EdgeType)> = HashSet::new();
        let mut edges: Vec<&EdgeRec> = edges
            .iter()
            .filter(|e| !is_open(&e.method))
            .filter(|e| {
                nodes
                    .get(&e.from)
                    .is_some_and(|n| n.service == x.node.name && !n.is_test)
            })
            .collect();
        edges.sort_by_key(|e| (Certainty::of(e), e.to.clone(), e.evidence_file.clone(), e.start_line));
        for e in edges {
            if seen.insert((e.to.clone(), e.edge_type)) {
                if let Some(t) = nodes.get(&e.to) {
                    rows.push((Certainty::of(e), edge_row(e, t, &nodes)));
                }
            }
        }
        let files: Vec<String> = a.files_of_service(&x.node.name)?;
        late = a.late_queries(&files, access)?;
        let by = a.nodes(late.iter().map(|r| r.id.clone()))?;
        late.retain(|r| !by.get(&r.id).is_some_and(|n| n.is_test));
        a.note("Each table is listed with the first place that reads it and the first that writes it.");
    } else {
        let without = match access {
            Access::Any => None,
            Access::Read => Some(EdgeType::WritesTo),
            Access::Write => Some(EdgeType::ReadsFrom),
        };
        let bounds = Bounds {
            without,
            ..a.bounds(Rule::Reaches)
        };
        let found = a.derive(Rule::Reaches, &x.ids(), Given::From, &bounds)?;
        nodes = facts_nodes(a, &found.facts)?;
        nodes.extend(x.parts.iter().map(|n| (n.id.clone(), n.clone())));
        // Every way each table is touched on the way, not only the first found.
        let walked: Vec<String> = found
            .facts
            .iter()
            .map(|f| f.to.clone())
            .chain(x.ids())
            .filter(|id| nodes.get(id).is_some_and(|n| n.label == Symbol))
            .collect();
        let mut how: HashMap<String, BTreeSet<EdgeType>> = HashMap::new();
        for e in a.store.edges(&walked, types, Direction::Out)? {
            if !is_open(&e.method) {
                how.entry(e.to).or_default().insert(e.edge_type);
            }
        }
        // Tables that are named on the way without a link.
        let code: Vec<&NodeRec> = walked
            .iter()
            .filter_map(|id| nodes.get(id))
            .filter(|n| matches!(n.kind.as_str(), kind::FUNCTION | kind::METHOD))
            .collect();
        (naming, late) = a.tables_named_in(&code, access, |t| how.contains_key(t))?;
        let sent = a.store.edges(&walked, &[EdgeType::Publishes], Direction::Out)?;
        let queues: BTreeSet<String> = a
            .nodes(sent.into_iter().map(|e| e.to))?
            .into_values()
            .map(|n| n.name)
            .collect();
        if !queues.is_empty() {
            a.note(format!(
                "Code on the way sends messages to {}: {}. What the code that takes them does with tables is not counted.",
                count_of(queues.len(), "queue", "queues"),
                named(queues, HEADLINE_NAMES)
            ));
        }
        a.note_common_calls(&code)?;
        // The same line can mean the table of each of several databases.
        let tables: Vec<&NodeRec> = found.facts.iter().filter_map(|f| nodes.get(&f.to)).collect();
        let called: HashMap<String, String> = tables
            .iter()
            .map(|t| t.id.clone())
            .zip(told_apart(&tables, &x.node))
            .map(|(id, name)| (id, name.replace('`', "")))
            .collect();
        for f in &found.facts {
            let Some(t) = nodes.get(&f.to).filter(|n| n.label == DbTable) else {
                continue;
            };
            let verbs: Vec<&str> = how
                .get(&f.to)
                .into_iter()
                .flatten()
                .map(|t| relation(*t).verb)
                .collect();
            let verbs = verbs.join(" and ");
            let by = passing(f, &nodes, true);
            let row = derived_row(f, t, &nodes, |_| String::new());
            // The place to open is the first statement that touches the table.
            let at = f.premises.last();
            rows.push((
                f.certainty,
                Row {
                    text: format!("{verbs} {}, nearest in {by}", called.get(&t.id).unwrap_or(&t.name)),
                    path: at.map(|e| e.evidence_file.clone()).unwrap_or_default(),
                    line: at.map_or(0, |e| e.start_line),
                    end_line: at.map_or(0, |e| e.end_line),
                    via: verbs.clone(),
                    ..row
                },
            ));
        }
        for e in &found.unresolved {
            let name = e.to.strip_prefix("unresolved:").unwrap_or(&e.to);
            open.push(Row {
                text: format!(
                    "{} {} {name}, target not known",
                    nodes.get(&e.from).map(display_name).unwrap_or_default(),
                    relation(e.edge_type).verb
                ),
                name: name.to_string(),
                path: e.evidence_file.clone(),
                line: e.start_line,
                end_line: e.end_line,
                via: if e.edge_type == EdgeType::CallsApi {
                    REQUEST_OPEN.into()
                } else {
                    "target not known".into()
                },
                ..Row::default()
            });
        }
    }
    let Told { certain, maybe, why } = told(&rows, &nodes, &x.node);
    let verb = match access {
        Access::Any => "uses",
        Access::Read => "reads",
        Access::Write => "writes",
    };
    let unsure = !open.is_empty() || !naming.is_empty() || !late.is_empty() || a.stopped;
    let list = |n: &[String]| first_of(n, 6);
    let mut headline = match (certain.len(), maybe.len()) {
        (0, 0) => format!("The graph knows no table that {} {verb}.", x.name()),
        (0, m) => format!(
            "The graph knows no table that {} certainly {verb}. It may use {}, {}: {}.",
            x.name(),
            count_of(m, "table", "tables"),
            why.over(),
            list(&maybe)
        ),
        (c, m) => format!(
            "{} {verb} {}: {}.{}",
            x.name(),
            at_least(c, "table", "tables", unsure || m > 0),
            list(&certain),
            if m > 0 {
                format!(
                    " It may use {}, {}: {}.",
                    count_of(m, "more", "more"),
                    why.over(),
                    list(&maybe)
                )
            } else {
                String::new()
            }
        ),
    };
    if !open.is_empty() {
        let requests = open.iter().any(|r| r.via == REQUEST_OPEN);
        headline.push_str(&format!(
            " {} on the way {} no known target, so a table behind {} would be missing.",
            if requests {
                count_of(open.len(), "request", "calls and requests")
            } else {
                count_of(open.len(), "call", "calls")
            },
            if open.len() == 1 { "has" } else { "have" },
            if open.len() == 1 { "it" } else { "them" }
        ));
    }
    if !naming.is_empty() {
        headline.push_str(&format!(
            " Code on the way also names {}, without a link that says how.",
            named(naming.iter().map(|r| r.name.clone()), 6)
        ));
    }
    if !late.is_empty() {
        headline.push_str(&format!(" {}, so a table can be missing.", late_queries(late.len())));
    }
    let mut groups = a.groups("Tables", rows);
    groups.push(a.group("Tables named on the way, without a link", Certainty::Unknown, naming));
    groups.push(a.group(LATE, Certainty::Unknown, late));
    groups.push(a.group("Calls on the way whose target is not known", Certainty::Unknown, open));
    a.note(TABLES_KNOWN);
    a.finish(
        Form::Tables,
        format!("Which tables {} {verb}", introduced(&x.node)),
        headline,
        groups,
    )
}
