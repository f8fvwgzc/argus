//! Whole-graph views: symbol metrics (rank, community, degree), the graph
//! overview, the architecture summary and the repository map. These are what
//! an agent reads once to orient itself, instead of listing directories.

use crate::algo::{cohesion, louvain, pagerank};
use crate::budget::{count, Budget};
use crate::names::display_name;
use crate::pack::{commit_line, provenance, symbol_line};
use crate::render::{first_of, see_all};
use crate::roles::{Place, Roles};
use crate::sections::{shares, Row, Section};
use anyhow::Result;
use argus_core::{content_hash, method, Direction, EdgeRec, EdgeType, Hit, NodeLabel, NodeRec, PageRec, SymbolMetrics};
use argus_store::GraphStore;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// Slug of the generated overview page.
pub const OVERVIEW_SLUG: &str = "graph-overview";
/// Slug of the generated architecture page.
pub const ARCHITECTURE_SLUG: &str = "graph-architecture";
/// Kind of generated pages.
pub const GRAPH_PAGE_KIND: &str = "graph";

/// Communities smaller than this are not listed.
const MIN_COMMUNITY: usize = 3;
const MAX_COMMUNITIES: usize = 12;

/// Rank, community and degree of every symbol that has at least one edge.
///
/// Rank is PageRank where a symbol passes rank to what it calls, references
/// or inherits from, weighted by edge confidence: what much of the code
/// depends on ranks high. Test edges do not count. Communities are Louvain
/// groups over the same edges, ignoring direction.
pub fn compute_metrics(store: &dyn GraphStore) -> Result<(Vec<SymbolMetrics>, Vec<Community>)> {
    let edges = store.symbol_graph()?;
    let mut index: BTreeMap<&str, usize> = BTreeMap::new();
    for (from, to, _, _) in &edges {
        for id in [from.as_str(), to.as_str()] {
            let next = index.len();
            index.entry(id).or_insert(next);
        }
    }
    // BTreeMap iteration is by id, but indices were handed out in edge order;
    // rebuild them in id order so the result does not depend on edge order.
    let ids: Vec<&str> = index.keys().copied().collect();
    let index: HashMap<&str, usize> = ids.iter().enumerate().map(|(i, id)| (*id, i)).collect();
    let n = ids.len();
    let mut links: Vec<(usize, usize, f64)> = Vec::new();
    let mut neighbours: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); n];
    for (from, to, edge_type, confidence) in &edges {
        let (a, b) = (index[from.as_str()], index[to.as_str()]);
        if a == b || *edge_type == EdgeType::TestedBy {
            continue;
        }
        links.push((a, b, *confidence));
        neighbours[b].insert(a);
        // To name many others brings nobody nearer to them.
        if *edge_type != EdgeType::References {
            neighbours[a].insert(b);
        }
    }
    links.sort_by(|x, y| (x.0, x.1).cmp(&(y.0, y.1)).then(x.2.total_cmp(&y.2)));
    let rank = pagerank(n, &links, 0.85, 60, None);
    let community = louvain(n, &links);

    let metrics: Vec<SymbolMetrics> = (0..n)
        .map(|i| SymbolMetrics {
            id: ids[i].to_string(),
            rank: rank[i],
            community: community[i] as i64,
            degree: neighbours[i].len() as i64,
        })
        .collect();

    let mut members: BTreeMap<usize, BTreeSet<usize>> = BTreeMap::new();
    for (i, c) in community.iter().enumerate() {
        members.entry(*c).or_default().insert(i);
    }
    let communities: Vec<Community> = members
        .into_iter()
        .filter(|(_, m)| m.len() >= MIN_COMMUNITY)
        .map(|(c, m)| {
            let mut by_rank: Vec<usize> = m.iter().copied().collect();
            by_rank.sort_by(|a, b| rank[*b].total_cmp(&rank[*a]).then(ids[*a].cmp(ids[*b])));
            Community {
                id: c as i64,
                size: m.len(),
                cohesion: cohesion(&m, &links),
                top: by_rank.iter().take(8).map(|i| ids[*i].to_string()).collect(),
            }
        })
        .collect();
    Ok((metrics, communities))
}

/// A group of symbols that are connected more to each other than to the rest.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Community {
    pub id: i64,
    pub size: usize,
    /// Share of member pairs that are directly connected.
    pub cohesion: f64,
    /// Ids of the highest-ranked members, best first.
    pub top: Vec<String>,
}

/// Recompute the metrics, store them, and rebuild the generated pages.
/// Returns the number of symbols that got metrics.
pub fn refresh_graph_views(store: &dyn GraphStore, now: i64) -> Result<usize> {
    let ranked = rank_symbols(store, String::new())?;
    write_pages(store, &ranked.communities, now)?;
    Ok(ranked.symbols)
}

/// What a ranking run leaves besides the numbers on the symbols. Kept with the
/// graph, so that a run that changes no link need not rank again: that reads the
/// whole graph, and most edits change none.
#[derive(serde::Serialize, serde::Deserialize)]
pub(crate) struct Ranked {
    /// The [`basis`] of the run.
    pub basis: String,
    /// How many symbols have the numbers. A symbol that is a new row has none.
    pub symbols: usize,
    /// The communities the overview lists.
    pub communities: Vec<Community>,
}

/// What the metrics of a graph with these links are computed from, as one word:
/// graphs with the same one have the same metrics. Links of which nobody knows
/// where they end do not count. The version of Argus stands for how it computes.
pub(crate) fn basis(edges: &[EdgeRec]) -> String {
    let mut all = env!("CARGO_PKG_VERSION").as_bytes().to_vec();
    for e in edges.iter().filter(|e| e.method != method::UNRESOLVED) {
        for part in [e.edge_type.as_str(), &e.from, &e.to] {
            all.extend(part.as_bytes());
            all.push(0);
        }
        all.extend(e.confidence.to_bits().to_le_bytes());
    }
    content_hash(&all)
}

/// Compute the metrics of a graph with this [`basis`] and store them.
pub(crate) fn rank_symbols(store: &dyn GraphStore, basis: String) -> Result<Ranked> {
    let (metrics, communities) = compute_metrics(store)?;
    store.set_metrics(&metrics)?;
    Ok(Ranked {
        basis,
        symbols: metrics.len(),
        communities: listed(&communities).into_iter().cloned().collect(),
    })
}

/// The communities the overview lists, the largest first.
fn listed(communities: &[Community]) -> Vec<&Community> {
    let mut listed: Vec<&Community> = communities.iter().collect();
    listed.sort_by(|a, b| b.size.cmp(&a.size).then(a.id.cmp(&b.id)));
    listed.truncate(MAX_COMMUNITIES);
    listed
}

/// Rebuild the generated pages. One that would say the same stays as it is.
pub(crate) fn write_pages(store: &dyn GraphStore, communities: &[Community], now: i64) -> Result<()> {
    for (slug, title, body) in [
        (OVERVIEW_SLUG, "Graph overview", overview(store, communities)?),
        (ARCHITECTURE_SLUG, "Architecture", architecture(store, None)?),
    ] {
        if store.get_page(slug)?.is_some_and(|old| old.body == body) {
            continue;
        }
        store.put_page(&PageRec {
            id: argus_core::stable_id(&["page", slug]),
            slug: slug.to_string(),
            title: title.to_string(),
            body,
            tags: vec!["graph".to_string()],
            kind: GRAPH_PAGE_KIND.to_string(),
            updated_at: now,
            last_memory_seen_at: 0,
        })?;
    }
    Ok(())
}

fn stat(stats: &[(String, i64)], key: &str) -> i64 {
    stats.iter().find(|(k, _)| k == key).map(|(_, v)| *v).unwrap_or(0)
}

/// The orientation text: size, services, the symbols most of the code depends
/// on, the communities, and where the graph is unsure.
pub fn overview(store: &dyn GraphStore, communities: &[Community]) -> Result<String> {
    let stats = store.stats()?;
    let commit = store.repository()?.map(|(_, c)| c).unwrap_or_default();
    let mut out = String::from("# Graph overview\n");
    out.push_str(&format!(
        "{} files, {} symbols, {} services, {} endpoints, {} tables, {} queues.\n",
        stat(&stats, "files"),
        stat(&stats, "symbols"),
        stat(&stats, "services"),
        stat(&stats, "endpoints"),
        stat(&stats, "tables"),
        stat(&stats, "queues")
    ));

    let top = most_used(store, None, 10)?;
    if !top.is_empty() {
        out.push_str("\n## Most depended-on symbols\n");
        let nodes: HashMap<String, NodeRec> = store
            .nodes(&top.iter().map(|h| h.id.clone()).collect::<Vec<_>>())?
            .into_iter()
            .map(|n| (n.id.clone(), n))
            .collect();
        for h in &top {
            if let Some(n) = nodes.get(&h.id) {
                out.push_str(&format!("- {}\n", symbol_line(n, true)));
            }
        }
    }

    let listed = listed(communities);
    if !listed.is_empty() {
        out.push_str("\n## Communities (symbols that work together)\n");
        let ids: Vec<String> = listed.iter().flat_map(|c| c.top.iter().cloned()).collect();
        let nodes: HashMap<String, NodeRec> = store.nodes(&ids)?.into_iter().map(|n| (n.id.clone(), n)).collect();
        for c in listed {
            let names: Vec<&str> = c
                .top
                .iter()
                .filter_map(|id| nodes.get(id))
                .map(|n| n.qualified_name.as_str())
                .collect();
            let Some(hub) = names.first() else { continue };
            out.push_str(&format!(
                "- c{} around `{}`: {} symbols, cohesion {:.2}. {}\n",
                c.id,
                hub,
                c.size,
                c.cohesion,
                names.join(", ")
            ));
        }
    }

    // `calls_api_inferred` counts the edges of the kind `CALLS_API`.
    let of = |how: &str| {
        let counts = stats.iter().filter(|(_, n)| *n > 0);
        let kinds = counts.filter_map(|(key, n)| Some(format!("{n} {}", key.strip_suffix(how)?.to_uppercase())));
        kinds.collect::<Vec<String>>().join(", ")
    };
    let (guesses, open) = (of("_inferred"), of("_unresolved"));
    if !guesses.is_empty() || !open.is_empty() {
        out.push_str("\n## Where the graph is unsure\n");
        for (how, kinds) in [("Inferred", guesses), ("Unresolved", open)] {
            if !kinds.is_empty() {
                out.push_str(&format!("{how}: {kinds}.\n"));
            }
        }
        out.push_str(
            "Inferred edges are guesses: by a name, by the path of a request or through a base type. Unresolved edges \
             have several candidates and no target.\n",
        );
    }
    out.push_str(&commit_line(&commit));
    Ok(out)
}

/// Names of the symbols at the other end of `edges`, with provenance marks,
/// sorted and de-duplicated.
fn ends(edges: &[EdgeRec], take_from: bool, names: &HashMap<String, NodeRec>) -> Vec<String> {
    let mut out: Vec<String> = edges
        .iter()
        .filter_map(|e| {
            let id = if take_from { &e.from } else { &e.to };
            let n = names.get(id)?;
            Some(format!(
                "{}{}",
                if n.qualified_name.is_empty() {
                    &n.name
                } else {
                    &n.qualified_name
                },
                provenance(&e.method, e.confidence)
            ))
        })
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The same names as other answers print them, which is shorter, and how many are not of tests:
/// first what the source says, then what is guessed, and last what is of tests.
fn ends_in_short(edges: &[EdgeRec], take_from: bool, names: &HashMap<String, NodeRec>) -> (Vec<String>, usize) {
    let mut found: BTreeSet<(bool, bool, String)> = BTreeSet::new();
    for e in edges {
        if let Some(n) = names.get(if take_from { &e.from } else { &e.to }) {
            let mark = provenance(&e.method, e.confidence);
            found.insert((n.is_test, !mark.is_empty(), display_name(n) + &mark));
        }
    }
    let of_code = found.iter().filter(|(is_test, ..)| !is_test).count();
    (found.into_iter().map(|(.., name)| name).collect(), of_code)
}

/// The heading of the architecture summary.
const ARCHITECTURE: &str = "# Architecture\n";
/// Things linked to a service, an endpoint, a queue or a table that a short line names.
const LINKED_NAMED: usize = 3;
/// A repository map of fewer tokens tells nothing.
const LEAST_MAP: usize = 100;

/// Services, their dependencies, and the endpoints, queues and tables that
/// connect them. With `service`, only what that service touches.
pub fn architecture(store: &dyn GraphStore, service: Option<&str>) -> Result<String> {
    let sections: String = sections(store, service)?.iter().map(Section::whole).collect();
    Ok(format!("{ARCHITECTURE}{sections}{}", commit_line(&commit_of(store)?)))
}

fn commit_of(store: &dyn GraphStore) -> Result<String> {
    Ok(store.repository()?.map(|(_, commit)| commit).unwrap_or_default())
}

/// [`architecture`] in an answer of at most `budget` tokens, with the most used symbols where
/// there is room for them. When it does not fit, every section has its share of the room, so that
/// a long one hides no other, and the names of the tables stand first: a table that is not told
/// here is soon made a second time.
pub fn architecture_within(store: &dyn GraphStore, service: Option<&str>, budget: usize) -> Result<String> {
    let sections = sections(store, service)?;
    let commit = commit_line(&commit_of(store)?);
    let whole: Vec<String> = sections.iter().map(Section::whole).collect();
    let mut needs: Vec<usize> = whole.iter().map(|text| about(text)).collect();
    let all = needs.iter().sum::<usize>() + count(ARCHITECTURE) + count(&commit);
    let map = |room: usize| match room {
        0..LEAST_MAP => Ok(String::new()),
        _ => map_of(store, service, room).map(|map| format!("\n{map}")),
    };
    if all <= budget {
        return Ok(format!(
            "{ARCHITECTURE}{}{}{commit}",
            whole.concat(),
            map(budget - all)?
        ));
    }
    let mut more = format!("\nNot all of it is shown. {}", see_all(all));
    if service.is_none() && sections[0].rows.len() > 1 {
        more.push_str(" With the name of a service as `service` it is about that one only.");
    }
    more.push('\n');
    let room = budget.saturating_sub(count(ARCHITECTURE) + count(&more) + count(&commit));
    let tables = sections.iter().position(|s| s.title == TABLES);
    let names = tables.map_or(0, |i| sections[i].room_for_names().min(room / 2));
    if let Some(i) = tables {
        needs[i] = needs[i].saturating_sub(names);
    }
    // The map takes what it is given.
    needs.push(usize::MAX);
    let shares = shares(&needs, room - names);
    let told = |i: usize| {
        let room = shares[i] + if tables == Some(i) { names } else { 0 };
        match shares[i] < needs[i] {
            true => sections[i].within(room),
            false => whole[i].clone(),
        }
    };
    let others = (0..sections.len()).filter(|i| tables != Some(*i));
    let told: String = tables.into_iter().chain(others).map(told).collect();
    let map = map(shares[sections.len()])?;
    Ok(format!("{ARCHITECTURE}{told}{map}{more}{commit}"))
}

/// So many characters of a section are counted.
const COUNTED: usize = 60_000;

/// The tokens of a section. Only the beginning of a very long one is counted, and the rest is
/// taken to be like it: it is larger than any answer, and to count all of it takes long.
fn about(text: &str) -> usize {
    match text.char_indices().nth(COUNTED) {
        Some((end, _)) => count(&text[..end]) * text.len() / end,
        None => count(text),
    }
}

const TABLES: &str = "Tables";

/// The services, and the endpoints, queues and tables that connect them.
fn sections(store: &dyn GraphStore, service: Option<&str>) -> Result<Vec<Section>> {
    let mut services = store.nodes_by_label(NodeLabel::Service, 10_000)?;
    services.sort_by(|a, b| a.name.cmp(&b.name));
    let service_ids: Vec<String> = services.iter().map(|s| s.id.clone()).collect();
    let service_names: HashMap<String, NodeRec> = services.iter().map(|s| (s.id.clone(), s.clone())).collect();
    let depends = store.edges(&service_ids, &[EdgeType::DependsOn], Direction::Out)?;

    let mut rows = Vec::new();
    for s in &services {
        if service.is_some_and(|only| only != s.name) {
            continue;
        }
        let mine: Vec<EdgeRec> = depends.iter().filter(|e| e.from == s.id).cloned().collect();
        let needed: Vec<EdgeRec> = depends.iter().filter(|e| e.to == s.id).cloned().collect();
        let line = |needs: String, needed_by: String| {
            let or_nothing = |names: String| if names.is_empty() { "nothing".to_string() } else { names };
            format!(
                "- {}: depends on {}; used by {}",
                s.name,
                or_nothing(needs),
                or_nothing(needed_by)
            )
        };
        let (needs, _) = ends_in_short(&mine, false, &service_names);
        let (needed_by, uses) = ends_in_short(&needed, true, &service_names);
        rows.push(Row {
            name: s.name.clone(),
            whole: line(
                ends(&mine, false, &service_names).join(", "),
                ends(&needed, true, &service_names).join(", "),
            ),
            short: line(first_of(&needs, LINKED_NAMED), first_of(&needed_by, LINKED_NAMED)),
            uses,
        });
    }
    let mut sections = vec![Section {
        title: "Services",
        rows,
    }];

    for (label, title, a_type, a_word, b_type, b_word) in [
        (
            NodeLabel::ApiEndpoint,
            "Endpoints",
            EdgeType::ExposesApi,
            "handled by",
            EdgeType::CallsApi,
            "called by",
        ),
        (
            NodeLabel::Queue,
            "Queues",
            EdgeType::Publishes,
            "published by",
            EdgeType::Consumes,
            "consumed by",
        ),
        (
            NodeLabel::DbTable,
            TABLES,
            EdgeType::WritesTo,
            "written by",
            EdgeType::ReadsFrom,
            "read by",
        ),
    ] {
        let mut nodes = store.nodes_by_label(label, 10_000)?;
        nodes.retain(|n| n.kind != argus_core::kind::UNRESOLVED);
        nodes.sort_by(|a, b| a.name.cmp(&b.name));
        if nodes.is_empty() {
            continue;
        }
        let ids: Vec<String> = nodes.iter().map(|n| n.id.clone()).collect();
        let edges = store.edges(&ids, &[a_type, b_type], Direction::In)?.into_iter();
        let (a_edges, b_edges): (Vec<EdgeRec>, Vec<EdgeRec>) = edges.partition(|e| e.edge_type == a_type);
        let symbol_ids: Vec<String> = a_edges
            .iter()
            .chain(&b_edges)
            .map(|e| e.from.clone())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        let symbols: HashMap<String, NodeRec> = store
            .nodes(&symbol_ids)?
            .into_iter()
            .map(|n| (n.id.clone(), n))
            .collect();
        let mut rows = Vec::new();
        for n in &nodes {
            let a: Vec<EdgeRec> = a_edges.iter().filter(|e| e.to == n.id).cloned().collect();
            let b: Vec<EdgeRec> = b_edges.iter().filter(|e| e.to == n.id).cloned().collect();
            if let Some(only) = service {
                let touches = a
                    .iter()
                    .chain(&b)
                    .any(|e| symbols.get(&e.from).is_some_and(|s| s.service == only));
                if !touches && n.service != only {
                    continue;
                }
            }
            let line = |a_names: String, b_names: String| {
                let mut line = format!("- {}", n.name);
                for (word, names) in [(a_word, a_names), (b_word, b_names)] {
                    if !names.is_empty() {
                        line.push_str(&format!("  {word} {names}"));
                    }
                }
                line
            };
            let (a_names, a_uses) = ends_in_short(&a, true, &symbols);
            let (b_names, b_uses) = ends_in_short(&b, true, &symbols);
            rows.push(Row {
                name: n.name.clone(),
                whole: line(ends(&a, true, &symbols).join(", "), ends(&b, true, &symbols).join(", ")),
                short: line(first_of(&a_names, LINKED_NAMED), first_of(&b_names, LINKED_NAMED)),
                // To handle an endpoint is no use of it.
                uses: if label == NodeLabel::ApiEndpoint {
                    b_uses
                } else {
                    a_uses + b_uses
                },
            });
        }
        if !rows.is_empty() {
            sections.push(Section { title, rows });
        }
    }
    Ok(sections)
}

/// The symbols most of the code depends on: those that people write before those that
/// are generated or copied. What stands in for something in tests is none of them.
fn most_used(store: &dyn GraphStore, service: Option<&str>, most: usize) -> Result<Vec<Hit>> {
    let roles = Roles::read(store)?;
    let mut top = store.top_ranked(service, None, most * 8)?;
    top.retain(|h| roles.place_of(&h.file_path) != Place::ForTests);
    top.sort_by_key(|h| roles.place_of(&h.file_path));
    top.truncate(most);
    Ok(top)
}

/// The highest-ranked symbols as signatures, grouped by file, within a token
/// budget. A fixed-size map of the repository or of one service.
pub fn repo_map(store: &dyn GraphStore, service: Option<&str>, budget_tokens: usize) -> Result<String> {
    let footer = commit_line(&commit_of(store)?);
    let room = budget_tokens.saturating_sub(count(&footer));
    Ok(map_of(store, service, room)? + &footer)
}

/// Symbols that a map is chosen from.
const MOST_IN_MAP: usize = 400;
/// The tokens of the shortest line of a map, `  7  f`.
const LEAST_LINE: usize = 6;

/// [`repo_map`] without the line that names the commit.
fn map_of(store: &dyn GraphStore, service: Option<&str>, budget_tokens: usize) -> Result<String> {
    // One more than can fit, to know that there are more. The others are not read.
    let most = (budget_tokens / LEAST_LINE + 1).min(MOST_IN_MAP);
    let top = most_used(store, service, most)?;
    let nodes: HashMap<String, NodeRec> = store
        .nodes(&top.iter().map(|h| h.id.clone()).collect::<Vec<_>>())?
        .into_iter()
        .map(|n| (n.id.clone(), n))
        .collect();
    let mut budget = Budget::new(budget_tokens);
    budget.force(12);
    // Files in the order their best symbol ranks; symbols by line inside a file.
    let mut files: Vec<String> = Vec::new();
    let mut by_file: BTreeMap<String, Vec<&NodeRec>> = BTreeMap::new();
    let mut all_fit = true;
    for h in &top {
        let Some(n) = nodes.get(&h.id) else { continue };
        let line = format!(
            "  {}  {}",
            n.start_line,
            if n.signature.is_empty() {
                &n.qualified_name
            } else {
                &n.signature
            }
        );
        let new_file = !by_file.contains_key(&n.file_path);
        let cost = count(&line) + 1 + if new_file { count(&n.file_path) + 2 } else { 0 };
        if !budget.take(cost) {
            all_fit = false;
            continue;
        }
        if new_file {
            files.push(n.file_path.clone());
        }
        by_file.entry(n.file_path.clone()).or_default().push(n);
    }
    let mut out = String::from("# Repository map (most depended-on symbols)\n");
    for file in files {
        out.push_str(&format!("{file}:\n"));
        let mut symbols = by_file.remove(&file).unwrap_or_default();
        symbols.sort_by_key(|n| n.start_line);
        for n in symbols {
            out.push_str(&format!(
                "  {}  {}\n",
                n.start_line,
                if n.signature.is_empty() {
                    &n.qualified_name
                } else {
                    &n.signature
                }
            ));
        }
    }
    if top.is_empty() {
        out.push_str("No ranked symbols yet. Run `argus index` first.\n");
    }
    if !all_fit {
        out.push_str("There are more symbols than fit here.\n");
    }
    Ok(out)
}
