//! The evidence pack: what a session needs to know about the code before it
//! starts, in one compact text under a token budget.
//!
//! Order of work: seeds, expansion in both directions, ranking by proximity to
//! the seeds, then filling the budget in rank order. The line of a seed is never
//! cut; a pack that had to leave things out names the nearest of them.

mod around;
mod short;
mod source;
mod way;

use crate::algo::pagerank;
use crate::already::already_there;
use crate::ask::{word_at, Names};
use crate::budget::{count, Budget, DEFAULT_PACK_BUDGET};
use crate::definitions;
use crate::far_tests::{far_tests, FarTests};
use crate::file_now::FileNow;
use crate::may_run::{is_constructor, tell_bases};
use crate::names::display_name;
use crate::near_tables::words;
use crate::render::{describe, entry, site};
use crate::seeds::{starting_points, Seed, SeedOptions, StartingPoints};
use crate::traverse::{
    beyond_dependents, dependencies_of, dependents_of_parts, fixtures_among, with_members, Beyond, Reached, Walk,
    WalkOptions,
};
use crate::whole_type::where_the_rest_is;
use anyhow::Result;
use argus_core::{fact, kind, method, EdgeRec, Hit, NodeLabel, NodeRec};
use argus_store::GraphStore;
use around::{left_out_line, Entry, Place, Section};
use serde::Serialize;
use short::{about_names, about_users, by_message_apart, in_short, Around, Links, FEW_PLACES};
pub(crate) use short::{guessed, with_fixtures};
use source::Source;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone)]
pub struct PackOptions {
    pub budget: usize,
    pub max_seeds: usize,
    pub service: Option<String>,
    /// How far to follow what the seeds use.
    pub depth_uses: u8,
    /// How far to follow what uses the seeds (the change impact).
    pub depth_used_by: u8,
    pub max_nodes: usize,
    /// The pack's first line. `None`: `# Context for: <task>`, the task
    /// repeated. A caller that places the pack right after the task's own
    /// text gives a short line here instead; the seeds are still found from
    /// the whole task.
    pub header: Option<String>,
    /// Symbol id -> hash of the source this session already received. A seed
    /// whose source is unchanged gets a one-line pointer instead, and the
    /// budget goes to what the session has not seen.
    pub shown: HashMap<String, String>,
    /// A section about the code that was measured (where the time goes), with
    /// its own heading. It is written whole before the starting points, and its
    /// tokens come out of the budget of the rest. A starting point whose source
    /// it shows does not get that source again.
    pub measured: Option<String>,
    /// The marks of what the conversation was told before about what the
    /// project has already ([`EvidencePack::tells`]). It is not told again.
    pub told: BTreeSet<String>,
    /// The [`starting_points`] of the same task with `max_seeds` and `service`, when the caller
    /// has them. Finding them takes a good part of the time of a pack.
    pub start: Option<StartingPoints>,
}

/// Said instead of a source the session already received, unchanged.
pub const SHOWN_EARLIER: &str = "  (source returned earlier in this session, unchanged; ask get_relevant_source for it if it is no longer in your context)\n";

impl Default for PackOptions {
    fn default() -> Self {
        PackOptions {
            budget: DEFAULT_PACK_BUDGET,
            max_seeds: 4,
            service: None,
            depth_uses: 1,
            depth_used_by: 2,
            max_nodes: 80,
            header: None,
            shown: HashMap::new(),
            measured: None,
            told: BTreeSet::new(),
            start: None,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct EvidencePack {
    pub task: String,
    /// The text for the model.
    pub text: String,
    pub tokens: usize,
    pub budget: usize,
    /// Indexed commit, "" outside git.
    pub commit: String,
    pub seeds: Vec<Hit>,
    /// Production files of the seeds and of what depends on them.
    pub files: Vec<String>,
    pub services: Vec<String>,
    /// Tests that reach the seeds.
    pub tests: Vec<String>,
    /// Tests that are linked to the seeds through a message only: whether they run them is not
    /// known.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tests_by_message: Vec<String>,
    /// Symbols listed in the text, and symbols left out for the budget.
    pub shown: usize,
    pub omitted: usize,
    pub unresolved_edges: i64,
    pub inferred_edges: usize,
    /// Seeds whose whole source the text shows: (symbol id, hash of that
    /// source), for a caller that remembers what a session received.
    pub full_sources: Vec<(String, String)>,
    /// Seeds given [`SHOWN_EARLIER`] instead of their source.
    pub pointed: Vec<String>,
    /// Marks of what the text tells of what the project has already, for
    /// [`PackOptions::told`] of the next pack.
    pub tells: Vec<String>,
}

/// Tokens of the section about what is there already at most, and the share of
/// a small pack it may take.
const ALREADY_TOKENS: usize = 400;
const ALREADY_SHARE: f64 = 0.3;
/// Share of the budget the source of the seeds may take together.
const SOURCE_SHARE: f64 = 0.6;
/// Share of it that the source leaves for the lines about what is around them,
/// when there are as many.
const AROUND_SHARE: f64 = 0.2;
/// Share of it for the ways between things that the request names.
const WAY_SHARE: f64 = 0.15;
/// Tokens of the lines around a piece of source.
const FENCE: usize = 8;
/// Tokens of the closing lines, which name what is not shown.
const CLOSING: usize = 150;
/// Lines of a section at most, apart from the users of the seeds.
const MOST_LINES: usize = 12;
/// Tests of one file that are named at most.
const FEW_TESTS: usize = 3;
/// A line that is longer gets no further name of a test.
const LONG_LINE: usize = 100;
/// Files that are named of tests which are further away than users are followed.
const FEW_FILES: usize = 3;
/// A pack with fewer tokens names one place where another names a few.
const SMALL_PACK: usize = 800;
/// A seed with more direct users than this is a shared part: a button, an
/// entity. A list of them would fill the pack and still not be whole.
const MANY_USERS: usize = 20;
/// Direct users of a shared part that are listed.
const FEW_USERS: usize = 5;

fn location(n: &NodeRec) -> String {
    if n.file_path.is_empty() {
        String::new()
    } else if n.end_line > n.start_line {
        format!("{}:{}-{}", n.file_path, n.start_line, n.end_line)
    } else {
        format!("{}:{}", n.file_path, n.start_line)
    }
}

/// `[inferred 0.50]` for anything that is not a verified edge; "" for static.
pub(crate) fn provenance(how: &str, confidence: f64) -> String {
    if how == method::STATIC {
        String::new()
    } else {
        format!(" [{how} {confidence:.2}]")
    }
}

/// One line for a symbol: where it is, what it is, and its signature and
/// the first line of its doc when `full`.
pub(crate) fn symbol_line(n: &NodeRec, full: bool) -> String {
    let mut line = symbol_head(n, full);
    if full && !n.doc.is_empty() {
        line.push_str("  -- ");
        line.push_str(&n.doc);
    }
    line
}

/// [`symbol_line`] without the doc.
fn symbol_head(n: &NodeRec, full: bool) -> String {
    let mut line = format!("{}  {} {}", location(n), n.kind, n.qualified_name);
    if full && !n.signature.is_empty() && n.signature != n.name {
        line.push_str("  ");
        line.push_str(&n.signature);
    }
    line
}

/// The source of a symbol exactly as its file has it but for the values that are
/// not shown ([`argus_index::withhold`]), with the doc comments and attributes
/// right above it. `None` when the file on disk is not the one that was indexed
/// (changed, deleted, unreadable) or its lines do not hold the symbol's range:
/// the stored body stands in then.
fn exact_source(store: &dyn GraphStore, root: Option<&Path>, n: &NodeRec) -> Option<Source> {
    let root = root?;
    if n.file_path.is_empty() || n.start_line < 1 || n.end_line < n.start_line {
        return None;
    }
    let file = FileNow::read(store, root, &n.file_path).ok()??;
    if !file.is_indexed() {
        return None;
    }
    let lines: Vec<&str> = file.text().lines().collect();
    let (start, end) = (n.start_line as usize - 1, n.end_line as usize);
    if end > lines.len() {
        return None;
    }
    let first = argus_index::leading_start(&n.file_path, &lines, start);
    Some(Source {
        file: n.file_path.clone(),
        lines: lines[first..end].iter().map(|line| line.to_string()).collect(),
        first: first + 1,
        start: start + 1,
        end,
    })
}

/// The source of a symbol, from its file or else as the index keeps it. Only a
/// symbol whose body is stored has one: a module's whole file is not its source.
fn source_of(store: &dyn GraphStore, root: Option<&Path>, n: &NodeRec) -> Result<Option<Source>> {
    let stored = store.symbol_body(&n.id)?.unwrap_or_default();
    if stored.trim().is_empty() {
        return Ok(None);
    }
    // An older graph has the values in its bodies.
    let stored = || argus_index::withhold(&n.file_path, stored.trim_end());
    Ok(exact_source(store, root, n).or_else(|| Source::stored(n, &stored())))
}

/// One line for an endpoint, table or queue.
pub(crate) fn resource_line(n: &NodeRec) -> String {
    match n.label {
        NodeLabel::ApiEndpoint => format!("endpoint {}", n.name),
        NodeLabel::DbTable => format!("table {}", n.name),
        NodeLabel::Queue => format!("{} {}", if n.kind.is_empty() { "queue" } else { &n.kind }, n.name),
        _ => format!("{} {}", n.kind, n.qualified_name),
    }
}

/// The members of the seeds that are a class or a file, by id, each with the seed
/// it belongs to. Who uses one of them uses the seed, though no edge leads to
/// that itself.
#[derive(Default)]
struct Members(HashMap<String, (String, NodeRec)>);

impl Members {
    fn read(store: &dyn GraphStore, seeds: &[&NodeRec]) -> Result<Members> {
        let known: HashSet<&str> = seeds.iter().map(|n| n.id.as_str()).collect();
        let mut members = HashMap::new();
        for seed in seeds {
            for member in with_members(store, std::slice::from_ref(*seed))?.split_off(1) {
                if !known.contains(member.id.as_str()) {
                    members.entry(member.id.clone()).or_insert((seed.id.clone(), member));
                }
            }
        }
        Ok(Members(members))
    }

    /// These seeds and all members, in the order of their ids.
    fn with(&self, seeds: &[String]) -> Vec<String> {
        let mut all: Vec<String> = seeds.iter().chain(self.0.keys()).cloned().collect();
        all.sort();
        all
    }

    /// The seed that `id` is a member of, and else `id` itself.
    fn whole<'a>(&'a self, id: &'a str) -> &'a str {
        self.0.get(id).map_or(id, |(seed, _)| seed)
    }

    /// Which of several `names` it is that code of a file uses: ` (uses Cart.total)`. Of one
    /// seed alone it says which of its members is used: ` (total)`.
    fn used(&self, id: &str, names: &HashMap<&str, String>, file: &str) -> String {
        let is_code = |(_, n): &&(String, NodeRec)| n.label == NodeLabel::Symbol && n.kind != kind::MODULE;
        match self.0.get(id).filter(is_code) {
            Some((_, n)) if names.len() == 1 => format!(" ({})", n.name),
            Some((_, n)) => format!(" (uses {})", display_name(n)),
            None if names.len() == 1 => String::new(),
            None => names.get(self.whole(id)).map_or(String::new(), |name| {
                // Within its own file a name needs no file behind it.
                let own = format!(" ({file})");
                format!(" (uses {})", name.strip_suffix(own.as_str()).unwrap_or(name))
            }),
        }
    }
}

/// Proximity of every walked node to the seeds: personalized PageRank over the
/// walked edges, restarted at the seeds in proportion to their relevance. Rank
/// flows mostly towards what a node depends on and half as much back.
fn proximity(seeds: &[Seed], members: &Members, nodes: &[&NodeRec], edges: &[&EdgeRec]) -> HashMap<String, f64> {
    let index: HashMap<&str, usize> = nodes.iter().enumerate().map(|(i, n)| (n.id.as_str(), i)).collect();
    let mut links: Vec<(usize, usize, f64)> = Vec::new();
    for e in edges {
        let (Some(&a), Some(&b)) = (index.get(members.whole(&e.from)), index.get(members.whole(&e.to))) else {
            continue;
        };
        if a == b {
            continue;
        }
        let Some(from_depends) = e.edge_type.from_depends_on_to() else {
            continue;
        };
        let (user, used) = if from_depends { (a, b) } else { (b, a) };
        links.push((user, used, e.confidence));
        links.push((used, user, e.confidence * 0.5));
    }
    let mut restart = vec![0.0; nodes.len()];
    for s in seeds {
        if let Some(&i) = index.get(s.hit.id.as_str()) {
            restart[i] = s.relevance.max(0.05);
        }
    }
    let rank = pagerank(nodes.len(), &links, 0.85, 40, Some(&restart));
    nodes.iter().zip(rank).map(|(n, r)| (n.id.clone(), r)).collect()
}

/// The symbols of a walk that are (or are not) tests, seeds left out, nearest
/// first and then by proximity to the seeds.
fn pick<'a>(
    list: &'a [Reached],
    tests: bool,
    seeds: &HashMap<String, NodeRec>,
    near: &HashMap<String, f64>,
) -> Vec<&'a Reached> {
    let mut v: Vec<&Reached> = list
        .iter()
        .filter(|r| r.node.label == NodeLabel::Symbol && r.node.is_test == tests && !seeds.contains_key(&r.node.id))
        .collect();
    v.sort_by(|a, b| {
        let (ra, rb) = (
            near.get(&a.node.id).copied().unwrap_or(0.0),
            near.get(&b.node.id).copied().unwrap_or(0.0),
        );
        a.hops
            .cmp(&b.hops)
            .then(rb.total_cmp(&ra))
            .then(a.node.qualified_name.cmp(&b.node.qualified_name))
    });
    v
}

/// The two ends of an edge as (who uses, what is used).
fn use_of(e: &EdgeRec) -> (&str, &str) {
    match e.edge_type.from_depends_on_to() {
        Some(false) => (&e.to, &e.from),
        _ => (&e.from, &e.to),
    }
}

/// What depends on the seeds and their members, and the seeds that are shared
/// parts with the number of their direct users ([`MANY_USERS`]). Those are
/// followed one step: behind the users of a button lies the whole program.
fn users_of(
    store: &dyn GraphStore,
    seeds: &[&NodeRec],
    members: &Members,
    walk: &WalkOptions,
) -> Result<(Walk, HashMap<String, usize>)> {
    let asked: Vec<String> = seeds.iter().map(|n| n.id.clone()).collect();
    let all = members.with(&asked);
    let metrics = store.metrics(&all).unwrap_or_default();
    let mut degrees: HashMap<&str, i64> = HashMap::new();
    for m in &metrics {
        *degrees.entry(members.whole(&m.id)).or_default() += m.degree;
    }
    // Who makes an object is a user of the constructor and linked to the class.
    let constructors: HashSet<&str> = seeds
        .iter()
        .filter(|n| is_constructor(n))
        .map(|n| n.id.as_str())
        .collect();
    let is_likely = |id: &&String| {
        let whole = members.whole(id);
        constructors.contains(whole) || degrees.get(whole).is_some_and(|d| *d > MANY_USERS as i64)
    };
    let likely: Vec<String> = all.iter().filter(is_likely).cloned().collect();
    if likely.is_empty() {
        return Ok((dependents_of_parts(store, &all, &asked, walk)?, HashMap::new()));
    }
    let direct = WalkOptions {
        depth: 1,
        max_nodes: usize::MAX,
        ..walk.clone()
    };
    let direct = dependents_of_parts(store, &likely, &asked, &direct)?;
    let code: HashSet<&str> = direct
        .reached
        .iter()
        .filter(|r| r.node.label == NodeLabel::Symbol && !r.node.is_test)
        .map(|r| r.node.id.as_str())
        .collect();
    let mut users: HashMap<&str, HashSet<&str>> = HashMap::new();
    for (user, used) in direct.edges.iter().map(use_of) {
        users.entry(members.whole(used)).or_default().insert(user);
    }
    let mut shared = HashMap::new();
    for (seed, users) in &users {
        let number = users.intersection(&code).count();
        if number > MANY_USERS {
            shared.insert(seed.to_string(), number);
        }
    }
    let is_shared = |id: &str| shared.contains_key(members.whole(id));
    let others: Vec<String> = all.iter().filter(|id| !is_shared(id)).cloned().collect();
    let mut found = match others.is_empty() {
        true => Walk::default(),
        false => dependents_of_parts(store, &others, &asked, walk)?,
    };
    let known: HashSet<String> = found.reached.iter().map(|r| r.node.id.clone()).collect();
    let is_new = |r: &Reached| {
        let uses = |seed: &String| {
            let users = users.get(seed.as_str());
            users.is_some_and(|users| users.contains(r.node.id.as_str()))
        };
        !known.contains(&r.node.id) && shared.keys().any(uses)
    };
    let new: Vec<Reached> = direct.reached.iter().filter(|r| is_new(r)).cloned().collect();
    let edges = direct.edges.iter().filter(|e| is_shared(use_of(e).1));
    found.edges.extend(edges.cloned());
    found.reached.extend(new);
    Ok((found, shared))
}

/// A task as the first line of an answer names it: its first line, cut at
/// [`HEADLINE_CHARS`]. The client has the whole text already; sending a long
/// one back costs its tokens a second time. For [`PackOptions::header`].
const HEADLINE_CHARS: usize = 200;

pub fn headline(task: &str) -> String {
    let first = task.trim().lines().next().unwrap_or("").trim();
    let total = task.trim().chars().count();
    if first.chars().count() <= HEADLINE_CHARS && first.chars().count() == total {
        return first.to_string();
    }
    let cut: String = first.chars().take(HEADLINE_CHARS).collect();
    format!("{cut}… ({total} characters)")
}

/// A pack without a starting point, for a request about something new: only
/// what the project has already for it. `None` when that is nothing.
pub fn already_pack(store: &dyn GraphStore, task: &str, opts: &PackOptions) -> Result<Option<EvidencePack>> {
    let (_, commit) = store.repository()?.unwrap_or_default();
    let header = opts.header.clone().unwrap_or_else(|| format!("# Context for: {task}"));
    let end = commit_line(&commit);
    let room = opts.budget.saturating_sub(count(&header) + count(&end) + 3);
    let Some(already) = already_there(store, task, &[], &opts.told, room.min(ALREADY_TOKENS))? else {
        return Ok(None);
    };
    let text = format!("{header}\n\n{}\n\n{end}", already.text);
    Ok(Some(EvidencePack {
        task: task.to_string(),
        tokens: count(&text),
        text,
        budget: opts.budget,
        commit,
        tells: already.tells,
        ..EvidencePack::default()
    }))
}

/// Build the evidence pack for a task.
pub fn evidence_pack(store: &dyn GraphStore, task: &str, opts: &PackOptions) -> Result<EvidencePack> {
    let (root, commit) = store.repository()?.unwrap_or_default();
    let root = (!root.is_empty()).then(|| PathBuf::from(root));
    let seed_opts = SeedOptions {
        max_seeds: opts.max_seeds,
        service: opts.service.clone(),
        ..SeedOptions::default()
    };
    let start = match &opts.start {
        Some(start) => start.clone(),
        None => starting_points(store, task, &seed_opts)?,
    };
    let seeds = &start.seeds;
    let mut pack = EvidencePack {
        task: task.to_string(),
        budget: opts.budget,
        commit: commit.clone(),
        ..EvidencePack::default()
    };
    let for_already = ALREADY_TOKENS.min((opts.budget as f64 * ALREADY_SHARE) as usize);
    if seeds.is_empty() {
        let already = already_there(store, task, &[], &opts.told, for_already)?.unwrap_or_default();
        let section = match already.text.as_str() {
            "" => String::new(),
            text => format!("\n{text}\n"),
        };
        pack.tells = already.tells;
        pack.text = format!(
            "{}\nNo symbol in the code graph matches this task. Search with other words, or name a file or symbol.\n{section}{}",
            opts.header.clone().unwrap_or_else(|| format!("# Context for: {task}")),
            commit_line(&commit)
        );
        pack.tokens = count(&pack.text);
        return Ok(pack);
    }

    let seed_ids: Vec<String> = seeds.iter().map(|s| s.hit.id.clone()).collect();
    let seed_nodes: HashMap<String, NodeRec> = store.nodes(&seed_ids)?.into_iter().map(|n| (n.id.clone(), n)).collect();
    let walk = |depth: u8| WalkOptions {
        depth,
        max_nodes: opts.max_nodes,
        ..WalkOptions::default()
    };
    let starts: Vec<&NodeRec> = seed_ids.iter().filter_map(|id| seed_nodes.get(id)).collect();
    let members = Members::read(store, &starts)?;
    let uses = dependencies_of(store, &seed_ids, &walk(opts.depth_uses))?;
    let (mut used_by, shared) = users_of(store, &starts, &members, &walk(opts.depth_used_by))?;
    let parts = members.with(&seed_ids);
    used_by.follow_tests(store, &parts, opts.max_nodes)?;
    tell_bases(store, used_by.reached.iter_mut().map(|r| &mut r.via))?;
    // Behind the users of a shared part nobody looks.
    let beyond = match shared.is_empty() {
        true => beyond_dependents(store, &parts, &used_by)?,
        false => Beyond {
            code: true,
            tests: true,
            ..Beyond::default()
        },
    };

    // Rank everything by proximity to the seeds.
    let mut all_nodes: Vec<&NodeRec> = starts.clone();
    all_nodes.extend(uses.reached.iter().chain(&used_by.reached).map(|r| &r.node));
    let all_edges: Vec<&EdgeRec> = uses.edges.iter().chain(&used_by.edges).collect();
    let near = proximity(seeds, &members, &all_nodes, &all_edges);
    let mut uses_symbols = pick(&uses.reached, false, &seed_nodes, &near);
    let used_by_symbols = pick(&used_by.reached, false, &seed_nodes, &near);
    let mut tests = pick(&used_by.reached, true, &seed_nodes, &near);
    tests.retain(|r| !used_by.is_helper(&r.node.id));
    let met: HashSet<&str> = tests.iter().map(|r| r.node.id.as_str()).collect();
    let near_tests = by_message_apart(tests, &used_by.reached.iter().collect::<Vec<_>>());
    let is_far = near_tests.0.is_empty();
    // The walk knows one way of each test, the shortest: a longer one can lead through no queue.
    let is_linked_near = !near_tests.1.is_empty();
    let mut far = match is_linked_near || is_far && starts.iter().any(|n| is_code(n)) {
        true => far_tests(store, &parts)?,
        false => FarTests::default(),
    };
    let steps = far.tests.iter_mut().chain(&mut far.between);
    tell_bases(store, steps.map(|r| &mut r.via))?;
    let on_the_way: Vec<&Reached> = used_by.reached.iter().chain(&far.between).collect();
    let (tests, by_message) = with_far(near_tests, &far, &met, &seed_nodes);
    let fixtures = fixtures_among(store, by_message.iter().map(|r| &r.node))?;
    let mut resources: Vec<(&'static str, &Reached)> = Vec::new();
    for (role, list) in [("uses", &uses.reached), ("affects", &used_by.reached)] {
        for r in list.iter().filter(|r| r.node.label != NodeLabel::Symbol) {
            resources.push((role, r));
        }
    }

    // What the pack says about the change, whatever the budget shows.
    let mut files: BTreeSet<String> = BTreeSet::new();
    let mut services: BTreeSet<String> = BTreeSet::new();
    for n in seed_nodes.values().chain(used_by_symbols.iter().map(|r| &r.node)) {
        if !n.is_test && !n.file_path.is_empty() {
            files.insert(n.file_path.clone());
        }
        if !n.is_test && !n.service.is_empty() {
            services.insert(n.service.clone());
        }
    }
    for r in used_by
        .reached
        .iter()
        .filter(|r| r.node.label != NodeLabel::Symbol && !r.node.service.is_empty())
    {
        services.insert(r.node.service.clone());
    }
    let mut unresolved: Vec<&EdgeRec> = uses.unresolved.iter().chain(&used_by.unresolved).collect();
    unresolved.sort_by(|a, b| (&a.evidence_file, a.start_line, &a.to).cmp(&(&b.evidence_file, b.start_line, &b.to)));
    unresolved.dedup_by(|a, b| a.from == b.from && a.to == b.to && a.edge_type == b.edge_type);
    let mut inferred: Vec<&EdgeRec> = all_edges
        .iter()
        .copied()
        .filter(|e| e.method == method::INFERRED)
        .collect();
    inferred.sort_by(|a, b| (&a.evidence_file, a.start_line, &a.to).cmp(&(&b.evidence_file, b.start_line, &b.to)));
    inferred.dedup_by(|a, b| a.from == b.from && a.to == b.to && a.edge_type == b.edge_type);

    // ---- fill the budget ---------------------------------------------------
    let mut budget = Budget::new(opts.budget);
    let mut text = String::new();
    // Kept back for the closing lines, which must always fit.
    let reserve = CLOSING.min((opts.budget / 10).max(60)).min(opts.budget / 4);
    budget.force(reserve);
    let emit_forced = |text: &mut String, budget: &mut Budget, line: &str| {
        budget.force(count(line) + 1);
        text.push_str(line);
        text.push('\n');
    };

    let header = opts.header.clone().unwrap_or_else(|| format!("# Context for: {task}"));
    emit_forced(&mut text, &mut budget, &header);

    // The conclusions the graph has already worked out, first: the model can
    // start from them instead of deriving them in its reasoning.
    let defined = definitions::others(store, &seed_ids);
    let sources = Names::new(store, root.as_deref())?;
    let of_starts = names_of(&starts);
    let links = Links {
        starts: &starts,
        names: &of_starts,
        members: &members,
        uses: &uses,
        used_by: &used_by,
        defined: &defined,
    };
    let (about, may_run) = about_users(store, &sources, &links, opts.budget < SMALL_PACK)?;
    let more_tests = match is_far {
        true => far.is_cut || far.more_by_calls,
        false => beyond.tests,
    };
    // Who takes a message that is sent here is found by the walk alone.
    let is_sent = far.is_sent_on || used_by.reached.iter().any(|r| r.node.label == NodeLabel::Queue);
    let more_by_message = far.is_cut || is_sent && beyond.tests;
    // Whether a call may be one more user is only looked for where a number can still be all.
    let is_open = may_run || beyond.code && more_tests || links.has_open_calls(&sources)?;
    let found = Around {
        starts: &starts,
        users: &used_by_symbols,
        tests: &tests,
        by_message: &by_message,
        fixtures: &fixtures,
        more_users: beyond.code || is_open,
        more_tests: is_open || more_tests,
        more_by_message,
        on_the_way: &on_the_way,
        is_far,
    };
    let ways = way::ways(store, seeds, &seed_nodes)?;
    let mut first = start.second_names.clone();
    first.extend(about_names(&start));
    let places = if opts.budget < SMALL_PACK { 1 } else { FEW_PLACES };
    first.extend(where_the_rest_is(store, &starts, places)?);
    if ways.is_empty() {
        first.extend(way::no_way(store, task, seeds, &seed_nodes)?);
    }
    for line in in_short(&found, &first, &about) {
        emit_forced(&mut text, &mut budget, &line);
    }
    emit_forced(
        &mut text,
        &mut budget,
        "Edges without a mark were resolved from the source and need no re-checking; only those marked inferred or unresolved do.",
    );

    let already = already_there(store, task, &starts, &opts.told, for_already)?.unwrap_or_default();
    if !already.text.is_empty() {
        emit_forced(&mut text, &mut budget, &format!("\n{}", already.text));
    }
    pack.tells = already.tells;

    // It has lines of code in it, as the files have them.
    let measured = argus_index::withhold("measured.rs", opts.measured.as_deref().map_or("", str::trim));
    if !measured.is_empty() {
        emit_forced(&mut text, &mut budget, &format!("\n{measured}"));
    }

    let for_code = opts.budget.saturating_sub(count(&measured) + count(&already.text));
    let share = |part: f64| (for_code as f64 * part) as usize;
    let mut left = share(WAY_SHARE);
    for way in ways {
        let cost = count(&way) + 1;
        if cost <= left && budget.take(cost) {
            left -= cost;
            text.push_str(&way);
        }
    }

    // What stands around the starting points. A type in the signature of one
    // comes first among what they use: a caller has to know it. Constants come
    // last: a function can read hundreds of them, and its source names them.
    let in_signature: HashSet<&str> = starts.iter().flat_map(|n| identifiers(&n.signature)).collect();
    uses_symbols.sort_by_key(|r| match r.node.kind.as_str() {
        _ if is_type(&r.node) && in_signature.contains(r.node.name.as_str()) => 0,
        kind::CONSTANT => 2,
        _ => 1,
    });
    let names: HashMap<&str, String> = all_nodes.iter().map(|n| (n.id.as_str(), display_name(n))).collect();
    let sections = [
        used_by_section(&used_by_symbols, &shared, &members, &used_by.edges, &of_starts),
        section(
            "Tests to run",
            "tests",
            test_entries(&to_run(&tests, &by_message, &met)),
        ),
        section(
            "Uses (what the starting points call or depend on)",
            "uses",
            uses_symbols.iter().map(|r| used_entry(r)).collect(),
        ),
        section("APIs, tables and queues", "", resource_entries(&resources)),
        section(
            "Check before relying on these (not verified by the graph)",
            "",
            unresolved.iter().map(|e| unresolved_entry(e, &names)).collect(),
        ),
    ];

    // The starting points: a line for each, never cut, and their source.
    emit_forced(&mut text, &mut budget, "\n## Start here");
    // Behind each of them stand its further definitions, with what fits of their source.
    let others = |n: &NodeRec| defined.get(&n.id).map_or(&[][..], Vec::as_slice);
    let further: Vec<Vec<NodeRec>> = starts.iter().map(|n| definitions::with_source(n, others(n))).collect();
    let places: Vec<&NodeRec> = starts
        .iter()
        .zip(&further)
        .flat_map(|(n, further)| std::iter::once(*n).chain(further))
        .collect();
    let is_start = |n: &NodeRec| seed_nodes.contains_key(&n.id);
    let also = |n: &NodeRec| definitions::named(others(n));
    let heads: Vec<String> = places.iter().map(|n| describe(n, false) + &also(n)).collect();
    let first_lines = places.iter().zip(&heads).filter(|(n, _)| is_start(n));
    budget.force(first_lines.map(|(_, head)| count(head) + 1).sum());
    let measured_source = measured.split("```").nth(1).map_or("", |code| code.trim_matches('\n'));
    let mut sources: Vec<Option<Source>> = Vec::new();
    let mut shown: Vec<Shown> = Vec::new();
    for node in &places {
        // The index keeps no text of a further definition.
        let source = match is_start(node) {
            true => source_of(store, root.as_deref(), node)?,
            false => exact_source(store, root.as_deref(), node),
        };
        let whole = source.as_ref().and_then(Source::whole);
        let whole = whole.as_deref().map_or("", str::trim_end);
        // The measured section has the lines of the symbol without its doc.
        shown.push(if !measured_source.is_empty() && whole.ends_with(measured_source) {
            Shown::There("above")
        } else if !whole.is_empty() && opts.shown.get(&node.id) == Some(&hash_of(whole)) {
            budget.force(count(SHOWN_EARLIER));
            pack.pointed.push(node.id.clone());
            Shown::Earlier
        } else {
            Shown::Nothing
        });
        // One line says what a value is.
        let is_wanted = matches!(shown.last(), Some(Shown::Nothing)) && node.kind != kind::CONSTANT;
        sources.push(source.filter(|_| is_wanted));
    }
    let kept = around::cost(&sections).min(share(AROUND_SHARE));
    let room = share(SOURCE_SHARE).min(budget.remaining().saturating_sub(kept));
    let said: BTreeSet<String> = argus_store::tokens(task).iter().flat_map(|w| words(w)).collect();
    let rationale = rationale_by_symbol(store, &seed_ids);
    let mut copies = copies_by_seed(seeds);
    show_sources(&sources, &mut shown, room, &said);
    // What was chosen has its room before the longer line of another one takes it.
    budget.force(shown.iter().map(Shown::cost).sum());
    for (at, shown) in shown.into_iter().enumerate() {
        let (node, head) = (places[at], &heads[at]);
        let is_there = matches!(shown, Shown::There(_));
        if !is_start(node) {
            // Its lines are named already.
            if is_there || matches!(shown, Shown::Nothing) {
                continue;
            }
            budget.force(count(head) + 1);
        }
        let whole_line = described(node) + &also(node);
        let more = (count(&whole_line) + 1).saturating_sub(count(head));
        let (mut line, mut block) = (head.clone(), String::new());
        match shown {
            Shown::Whole(code) | Shown::Part(code) => {
                let about = match code.contains(argus_index::NOT_SHOWN) && !text.contains(argus_index::ABOUT_NOT_SHOWN)
                {
                    true => format!("{}\n", argus_index::ABOUT_NOT_SHOWN),
                    false => String::new(),
                };
                budget.force(count(&about));
                if sources[at].as_ref().and_then(Source::whole).as_ref() == Some(&code) {
                    pack.full_sources.push((node.id.clone(), hash_of(&code)));
                }
                block = format!("```\n{code}\n```\n{about}");
            }
            Shown::There(place) => {
                let there = format!("  (in the source {place})");
                budget.force(count(&there));
                line.push_str(&there);
            }
            Shown::Earlier => block = SHOWN_EARLIER.to_string(),
            // The signature and the doc stand in the source, when it is shown.
            Shown::Nothing if budget.take(more) => line = whole_line,
            Shown::Nothing => {}
        }
        text.push_str(&line);
        text.push('\n');
        for copy in copies.remove(node.id.as_str()).into_iter().flatten() {
            let note = format!("  note: {copy} has the same content");
            if budget.take(count(&note) + 1) {
                text.push_str(&note);
                text.push('\n');
            }
        }
        for why in rationale.get(&node.id).into_iter().flatten().take(3) {
            let note = format!("  note: {why}");
            if !is_there && !block.contains(why.as_str()) && budget.take(count(&note) + 1) {
                text.push_str(&note);
                text.push('\n');
            }
        }
        text.push_str(&block);
    }

    let printed = around::print(&sections, &mut budget);
    text.push_str(&printed.text);

    // The closing lines come out of the reserve.
    let mut last = commit_line(&commit);
    if text.contains(argus_index::NOT_SHOWN) && !text.contains(argus_index::ABOUT_NOT_SHOWN) {
        last = format!("{}\n{last}", argus_index::ABOUT_NOT_SHOWN);
    }
    if !printed.left_out.is_empty() {
        let room = (budget.limit + reserve).saturating_sub(budget.used + count(&last) + 2);
        text.push('\n');
        text.push_str(&left_out_line(&printed.left_out, room));
    }
    text.push_str(&last);

    pack.tokens = count(&text);
    pack.text = text;
    pack.seeds = start.seeds.into_iter().map(|s| s.hit).collect();
    pack.files = files.into_iter().collect();
    pack.services = services.into_iter().collect();
    let names = |tests: &[&Reached]| tests.iter().map(|r| r.node.qualified_name.clone()).collect();
    pack.tests = names(&tests);
    pack.tests_by_message = names(&by_message);
    pack.shown = starts.len() + printed.shown;
    pack.omitted = printed.left_out.iter().map(|(_, place)| place.symbols).sum();
    pack.unresolved_edges = unresolved.len() as i64;
    pack.inferred_edges = inferred.len();
    Ok(pack)
}

/// How sentences name the starting points, by their ids: two of one name have their file
/// behind it.
fn names_of<'a>(starts: &[&'a NodeRec]) -> HashMap<&'a str, String> {
    let names: Vec<String> = starts.iter().map(|n| display_name(n)).collect();
    let is_double = |name: &String| names.iter().filter(|other| *other == name).count() > 1;
    let named = starts.iter().zip(&names).map(|(n, name)| match is_double(name) {
        true => (n.id.as_str(), format!("{name} ({})", n.file_path)),
        false => (n.id.as_str(), name.clone()),
    });
    named.collect()
}

/// The copies of the files that the starting points are in, by the id of the first of each.
fn copies_by_seed(seeds: &[Seed]) -> HashMap<&str, Vec<&str>> {
    let mut said: HashSet<&str> = HashSet::new();
    let mut out: HashMap<&str, Vec<&str>> = HashMap::new();
    for seed in seeds {
        let new = seed.copies.iter().map(String::as_str).filter(|path| said.insert(path));
        out.insert(&seed.hit.id, new.collect());
    }
    out
}

/// What a source is remembered by.
fn hash_of(source: &str) -> String {
    argus_core::content_hash(source.trim_end().as_bytes())
}

/// What a pack shows of the source of a starting point.
enum Shown {
    Nothing,
    /// The session has it already: [`SHOWN_EARLIER`].
    Earlier,
    /// Its lines are in a source that stands above or below.
    There(&'static str),
    Whole(String),
    Part(String),
}

impl Shown {
    /// What its lines of code take.
    fn cost(&self) -> usize {
        match self {
            Shown::Whole(code) | Shown::Part(code) => count(code) + FENCE,
            Shown::Nothing | Shown::Earlier | Shown::There(_) => 0,
        }
    }
}

/// Choose what is `shown` of the sources in `room` tokens together, the best
/// starting point first: the whole source when it fits into what is left, and
/// otherwise a part of it. `said` are the words of the request.
fn show_sources(sources: &[Option<Source>], shown: &mut [Shown], room: usize, said: &BTreeSet<String>) {
    let mut left = room;
    for (at, source) in sources.iter().enumerate() {
        let Some(source) = source else {
            continue;
        };
        let room = left.saturating_sub(FENCE);
        shown[at] = if is_in_one(source, sources, &shown[..at]) {
            Shown::There("above")
        } else if let Some(code) = source.fitting(room) {
            Shown::Whole(code)
        } else {
            // A method of a class that is a starting point too has its own lines, and
            // when it comes later, room for them.
            let mut inside = held_by(source, &sources[at + 1..]);
            let need = inside
                .iter()
                .map(|s| s.whole().map_or(room, |code| count(&code) + FENCE));
            let kept = need.sum::<usize>().min(room / 2);
            inside.extend(held_by(source, &sources[..at]));
            let part = source.part(room - kept, said, &inside);
            part.map_or(Shown::Nothing, Shown::Part)
        };
        left = left.saturating_sub(shown[at].cost());
    }
    // A method can be the better starting point, and its class is shown too.
    for (at, source) in sources.iter().enumerate() {
        let after = at + 1;
        if source
            .as_ref()
            .is_some_and(|s| is_in_one(s, &sources[after..], &shown[after..]))
        {
            shown[at] = Shown::There("below");
        }
    }
}

/// Those of `others` whose lines are all in `source`.
fn held_by<'a>(source: &Source, others: &'a [Option<Source>]) -> Vec<&'a Source> {
    others.iter().flatten().filter(|other| source.holds(other)).collect()
}

/// Whether one of `sources` is shown whole and has the lines of `source` in it.
fn is_in_one(source: &Source, sources: &[Option<Source>], shown: &[Shown]) -> bool {
    sources.iter().zip(shown).any(|(other, shown)| {
        matches!(shown, Shown::Whole(_)) && other.as_ref().is_some_and(|other| other.holds(source))
    })
}

/// The identifiers in a line of code.
fn identifiers(code: &str) -> impl Iterator<Item = &str> {
    code.split(|c: char| !c.is_alphanumeric() && c != '_')
        .filter(|w| !w.is_empty())
}

fn is_type(n: &NodeRec) -> bool {
    crate::members::is_type(&n.kind)
}

fn section(title: &'static str, role: &'static str, entries: Vec<Entry>) -> Section {
    Section {
        title,
        role,
        entries,
        most: MOST_LINES,
    }
}

/// Where a symbol is, what it is, its signature and the first line of its doc:
/// `shop/cart.py:10-18  def Cart.total(self, rate)  -- The sum of a cart.` The name
/// stands there once, and of a test nothing but the name.
fn described(n: &NodeRec) -> String {
    let line = describe(n, !n.is_test);
    let name = display_name(n);
    let Some(at) = word_at(&n.signature, &n.name) else {
        return line;
    };
    let (before, after) = (&n.signature[..at], &n.signature[at + n.name.len()..]);
    let twice = format!("  {} {name}  {}", n.kind, n.signature);
    line.replacen(&twice, &format!("  {before}{name}{after}"), 1)
}

/// A symbol, and `others` of its file, in the list of what is not shown.
fn place(n: &NodeRec, others: usize) -> Option<Place> {
    let more = if others > 0 {
        format!(" and {others} more")
    } else {
        String::new()
    };
    Some(Place {
        file: n.file_path.clone(),
        what: entry(n) + &more,
        symbols: 1 + others,
    })
}

/// The mark of what was not read from the source, with the line to look at.
fn mark(r: &Reached) -> String {
    let mark = provenance(&r.method, r.confidence);
    match r.via.method == method::STATIC || r.via.evidence_file.is_empty() {
        true => mark,
        false => format!("{mark} at {}:{}", r.via.evidence_file, r.via.start_line),
    }
}

/// Who uses the starting points, which have the names `of_starts`: `hop 1 shop/cart.py:
/// Cart.total 10-18 at 12`, and behind it which of them, or ` (add)` when that is the method
/// of the class that is used. Of the users of a shared part the first few, and the number of
/// the others.
fn used_by_section(
    users: &[&Reached],
    shared: &HashMap<String, usize>,
    members: &Members,
    edges: &[EdgeRec],
    of_starts: &HashMap<&str, String>,
) -> Section {
    let mut listed: BTreeMap<&str, usize> = shared.keys().map(|id| (id.as_str(), 0)).collect();
    let mut named: HashSet<&str> = HashSet::new();
    let mut entries: Vec<Entry> = Vec::new();
    let mut far: Vec<Entry> = Vec::new();
    for r in users {
        if let Some(n) = listed.get_mut(members.whole(&r.parent)) {
            *n += 1;
            if *n > FEW_USERS {
                continue;
            }
        }
        let is_far = r.hops > 1;
        named.insert(&r.node.id);
        let at = if is_far {
            String::new()
        } else {
            site(&r.via, &r.node.file_path) + &members.used(&r.parent, of_starts, &r.node.file_path)
        };
        let entry = Entry {
            head: format!(
                "hop {} {}{}",
                r.hops,
                r.node.file_path,
                provenance(&r.method, r.confidence)
            ),
            text: format!("{}{at}", entry(&r.node)),
            place: place(&r.node, 0),
            is_far,
        };
        if is_far { &mut far } else { &mut entries }.push(entry);
    }
    for id in listed.into_keys() {
        // One user can use several shared parts, and stands there for one of them.
        let of_this = edges.iter().map(use_of).filter(|(_, used)| members.whole(used) == id);
        let of_this: HashSet<&str> = of_this
            .map(|(user, _)| user)
            .filter(|user| named.contains(user))
            .collect();
        let others = shared[id].saturating_sub(of_this.len());
        if others == 0 {
            continue;
        }
        entries.push(Entry {
            text: format!(
                "and {others} more that use {} directly",
                of_starts.get(id).map_or(id, String::as_str)
            ),
            ..Entry::default()
        });
    }
    entries.extend(far);
    Section {
        title: "Used by (affected if the starting points change)",
        role: "used by",
        entries,
        most: usize::MAX,
    }
}

/// The tests that the walk `met`, those apart that are linked to a starting point through a message,
/// with what `far` knows of them and of others. Where the walk met none that runs a starting point,
/// all that do are added, else only those of which it knew the way through a message.
fn with_far<'a>(
    (mut tests, mut by_message): (Vec<&'a Reached>, Vec<&'a Reached>),
    far: &'a FarTests,
    met: &HashSet<&str>,
    seeds: &HashMap<String, NodeRec>,
) -> (Vec<&'a Reached>, Vec<&'a Reached>) {
    let is_far = tests.is_empty();
    let mut told: HashSet<&str> = tests.iter().map(|r| r.node.id.as_str()).collect();
    for r in far.tests.iter().filter(|r| !seeds.contains_key(&r.node.id)) {
        let id = r.node.id.as_str();
        if far.by_message.contains(id) {
            by_message.push(r);
        } else if (is_far || met.contains(id)) && told.insert(id) {
            tests.push(r);
        }
    }
    // Each is told once, by its shortest way.
    by_message.sort_by_key(|r| r.hops);
    by_message.retain(|r| told.insert(&r.node.id));
    (tests, by_message)
}

/// The tests that a pack lists, those `by_message` last: of each kind the nearest and all that the
/// walk `met`. Those that it did not meet are listed in a few files: there can be hundreds.
fn to_run<'a>(tests: &[&'a Reached], by_message: &[&'a Reached], met: &HashSet<&str>) -> Vec<&'a Reached> {
    let mut listed = Vec::new();
    for tests in [tests, by_message] {
        let nearest = tests.first().map_or(0, |r| r.hops);
        let mut files: BTreeSet<&str> = BTreeSet::new();
        for r in tests {
            let path = r.node.file_path.as_str();
            let has_room = || files.contains(path) || files.len() < FEW_FILES;
            if met.contains(r.node.id.as_str()) {
                listed.push(*r);
            } else if r.hops == nearest && has_room() {
                files.insert(path);
                listed.push(*r);
            }
        }
    }
    listed
}

/// A line for each file with tests, the one with the nearest first: `tests/test_cart.py:
/// test_total 5-9, test_empty 12-15 and 4 more`.
fn test_entries(tests: &[&Reached]) -> Vec<Entry> {
    let mut files: Vec<(String, Vec<&Reached>)> = Vec::new();
    for r in tests {
        let file = format!("{}{}", r.node.file_path, provenance(&r.method, r.confidence));
        match files.iter_mut().find(|(f, _)| *f == file) {
            Some((_, tests)) => tests.push(r),
            None => files.push((file, vec![r])),
        }
    }
    let line = |(file, tests): (String, Vec<&Reached>)| {
        let mut text = format!("{file}: {}", entry(&tests[0].node));
        let mut named = 1;
        for r in tests.iter().take(FEW_TESTS).skip(1) {
            if text.len() > LONG_LINE {
                break;
            }
            text.push_str(&format!(", {}", entry(&r.node)));
            named += 1;
        }
        if tests.len() > named {
            text.push_str(&format!(" and {} more", tests.len() - named));
        }
        Entry {
            text,
            place: place(&tests[0].node, tests.len() - 1),
            ..Entry::default()
        }
    };
    files.into_iter().map(line).collect()
}

/// Something the starting points use, with its signature and its doc.
fn used_entry(r: &Reached) -> Entry {
    Entry {
        text: format!("{}{}", described(&r.node), mark(r)),
        place: place(&r.node, 0),
        ..Entry::default()
    }
}

fn resource_entries(resources: &[(&'static str, &Reached)]) -> Vec<Entry> {
    let line = |(role, r): &(&str, &Reached)| format!("{role} {}{}", resource_line(&r.node), mark(r));
    let lines: BTreeSet<String> = resources.iter().map(line).collect();
    let entry = |text| Entry {
        text,
        ..Entry::default()
    };
    lines.into_iter().map(entry).collect()
}

/// A call or a use whose target can be several things.
fn unresolved_entry(e: &EdgeRec, names: &HashMap<&str, String>) -> Entry {
    let name = |id: &str| match names.get(id) {
        Some(name) => name.clone(),
        None => id.strip_prefix("unresolved:").unwrap_or(id).to_string(),
    };
    Entry {
        text: format!(
            "{} -> {}  {} unresolved (several candidates)  at {}:{}",
            name(&e.from),
            name(&e.to),
            e.edge_type,
            e.evidence_file,
            e.start_line
        ),
        ..Entry::default()
    }
}

/// `1 file`, `3 files`.
fn count_of(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// Production code, about which "nobody uses it" and "no test" say something.
fn is_code(n: &NodeRec) -> bool {
    let is_a_file = matches!(n.kind.as_str(), kind::MODULE | kind::DOCUMENT | kind::SECTION);
    n.label == NodeLabel::Symbol && !n.is_test && !is_a_file
}

/// The line every answer ends with, so the reader knows how fresh it is.
pub fn commit_line(commit: &str) -> String {
    if commit.is_empty() {
        "commit (not a git repository)\n".to_string()
    } else {
        format!("commit {}\n", &commit[..commit.len().min(12)])
    }
}

/// `NOTE:` / `WHY:` comments of the given symbols. A store without the
/// lookup, or without such facts, gives none.
fn rationale_by_symbol(store: &dyn GraphStore, ids: &[String]) -> BTreeMap<String, Vec<String>> {
    let mut out: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for f in store.facts_of(ids, fact::RATIONALE).unwrap_or_default() {
        out.entry(f.symbol_id).or_default().push(f.key);
    }
    out
}
