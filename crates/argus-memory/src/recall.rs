//! Recalling facts for a query, under a token budget.
//!
//! The design follows hindsight's recall: several cheap retrieval arms run
//! side by side, each returning a ranked list of ids; the lists are fused by
//! rank; small boosts favour recent and repeatedly confirmed facts; the result
//! is packed until the budget is full, and told in rank order.

use crate::unasked::{is_commit, Request, MOST_COMMITS};
use anyhow::Result;
use argus_core::{memory_kind, MemoryRec, VectorTable};
use argus_retrieve::algo::{rrf, RRF_K};
use argus_retrieve::budget::{count, Budget};
use argus_retrieve::{starting_points, SeedOptions};
use argus_store::GraphStore;
use serde::Serialize;
use std::collections::{HashMap, HashSet};

/// Turns text into vectors. Optional: without one, recall uses the other arms.
pub trait Embedder: Send + Sync {
    /// A name that changes when the vectors would: model and dimension.
    fn name(&self) -> &str;
    fn embed(&self, texts: &[String]) -> Result<Vec<Vec<f32>>>;
}

#[derive(Debug, Clone)]
pub struct RecallOptions {
    /// Tokens the answer may take.
    pub budget: usize,
    /// Facts considered per arm.
    pub limit: usize,
    /// Keep only these kinds; empty = all.
    pub kinds: Vec<String>,
    /// Keep only facts carrying one of these tags; empty = all.
    pub tags: Vec<String>,
    /// Unix seconds, for the recency boost.
    pub now: i64,
    /// Admit facts that only the recency arm returned. `false` (the default, for
    /// injected packs): recency re-ranks facts another arm found, it never admits
    /// one, so a query with no keyword, entity or vector hit recalls nothing. Of the
    /// commits it finds only those the query is about, two at most beside those that it
    /// names.
    /// `true` (explicit recall, by a person or the agent): the old behaviour, the
    /// newest facts fill the answer when nothing matches.
    pub admit_recent_only: bool,
}

impl Default for RecallOptions {
    fn default() -> Self {
        RecallOptions {
            budget: 800,
            limit: 20,
            kinds: Vec::new(),
            tags: Vec::new(),
            now: 0,
            admit_recent_only: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Recalled {
    pub memory: MemoryRec,
    pub score: f64,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Recall {
    /// The facts that fit the budget, best first.
    pub items: Vec<Recalled>,
    /// The text for the model: one line per fact.
    pub text: String,
    pub tokens: usize,
    /// Facts that matched but did not fit.
    pub omitted: usize,
    /// The budget with which they would have fit as well.
    pub needed: usize,
    /// Facts only the recency arm returned; withheld unless `admit_recent_only`.
    /// Filled in both modes, so the two behaviours can be compared from one call.
    pub recency_only: usize,
    /// Distinct mass facts (more than `MASS_LINKS` links) kept out of the keyword,
    /// entity and vector arms in this call. Filled in both modes.
    pub mass_skipped: usize,
}

/// A fact linked to more nodes than this is a mass fact (a huge commit). It is
/// about everything and so about nothing: the query arms never return it.
pub const MASS_LINKS: usize = crate::history::MASS_FILES;

/// Cosine similarity below this is not a match (hindsight's semantic floor).
const MIN_SIMILARITY: f64 = 0.3;
const DAY: f64 = 86_400.0;

/// `clamp(1 - days/365, 0.1, 1)`: a fact from today is 1, a year old is 0.1.
fn recency(valid_at: i64, now: i64) -> f64 {
    let days = (now - valid_at).max(0) as f64 / DAY;
    (1.0 - days / 365.0).clamp(0.1, 1.0)
}

/// `clamp(0.5 + ln(proof_count)/10, 0, 1)`: confirmed facts rank a little higher.
fn proof(proof_count: i64) -> f64 {
    (0.5 + (proof_count.max(1) as f64).ln() / 10.0).clamp(0.0, 1.0)
}

/// Opens the tag that names the branch of a worktree where a fact was learned:
/// what it says of the code may hold only there until that is merged.
pub const BRANCH_TAG: &str = "branch:";

/// One line per fact: `- [decision] text (key; branch issue-1; 2026-11-12; x3)`.
pub fn fact_line(m: &MemoryRec) -> String {
    let mut notes: Vec<String> = Vec::new();
    if !m.key.is_empty() {
        notes.push(m.key.clone());
    }
    if let Some(branch) = m.tags.iter().find_map(|tag| tag.strip_prefix(BRANCH_TAG)) {
        notes.push(format!("branch {branch}"));
    }
    notes.push(date(m.valid_at));
    if m.proof_count > 1 {
        notes.push(format!("x{}", m.proof_count));
    }
    format!("- [{}] {} ({})", m.kind, m.text, notes.join("; "))
}

/// `YYYY-MM-DD` of a unix time, UTC.
pub fn date(unix: i64) -> String {
    // Civil-from-days (Howard Hinnant's algorithm), to avoid a date dependency.
    let days = unix.div_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02}")
}

fn is_mass(m: &MemoryRec) -> bool {
    m.links.len() > MASS_LINKS
}

/// `facts` without the mass ones, which are remembered in `mass`.
fn without_mass(facts: Vec<MemoryRec>, mass: &mut HashSet<String>) -> Vec<MemoryRec> {
    facts
        .into_iter()
        .filter(|m| {
            let big = is_mass(m);
            if big {
                mass.insert(m.id.clone());
            }
            !big
        })
        .collect()
}

/// The best of the ranked `facts`: `most` commits, and `most` others. A project has many commits, and
/// each names its files, so without slots of their own they would leave none for a decision. A commit
/// that `is_meant` needs no slot: twenty others about `.github/workflows` do not keep it out.
fn best(most: usize, facts: Vec<MemoryRec>, is_meant: impl Fn(&MemoryRec) -> bool) -> Vec<MemoryRec> {
    let (mut commits, mut others) = (0, 0);
    let has_slot = |m: &MemoryRec| {
        let taken = if is_commit(m) { &mut commits } else { &mut others };
        *taken += 1;
        *taken <= most || is_commit(m) && is_meant(m)
    };
    facts.into_iter().filter(has_slot).collect()
}

/// The entity arm's list: mass facts dropped, the rest ordered by the nodes
/// they share with the query over the square root of their own link count (a
/// fact about two things that both matter beats one about forty that touches
/// one of them), ties by newest `valid_at`, then id.
fn damped(found: Vec<(MemoryRec, i64)>, mass: &mut HashSet<String>) -> Vec<MemoryRec> {
    let mut scored: Vec<(f64, MemoryRec)> = found
        .into_iter()
        .filter(|(m, _)| {
            let big = is_mass(m);
            if big {
                mass.insert(m.id.clone());
            }
            !big
        })
        .map(|(m, shared)| (shared as f64 / (m.links.len().max(1) as f64).sqrt(), m))
        .collect();
    scored.sort_by(|(a, x), (b, y)| b.total_cmp(a).then(y.valid_at.cmp(&x.valid_at)).then(x.id.cmp(&y.id)));
    scored.into_iter().map(|(_, m)| m).collect()
}

/// Which of the ranked facts, given by what each costs, the budget holds, and
/// what they take of it. The best one is always in, and the other ones of the
/// first `named`, which the query names, go next. Up to half of the budget then
/// goes to the `known` ones, such as a decision: work that was done names its
/// files, so it matches many words, and three commits would leave no room for the
/// decision that the query is about. The rest goes by rank. A fact that is too
/// large is skipped and packing continues.
fn packed(costs: &[usize], known: &[bool], named: usize, tokens: usize) -> (Vec<bool>, usize) {
    let mut budget = Budget::new(tokens);
    let mut taken = vec![false; costs.len()];
    if let Some(best) = costs.first() {
        budget.force(*best);
        taken[0] = true;
    }
    for (i, cost) in costs.iter().enumerate().take(named).skip(1) {
        taken[i] = budget.take(*cost);
    }
    let mut kept = Budget::new(tokens / 2);
    for (i, cost) in costs.iter().enumerate().skip(1) {
        let has_room = known[i] && *cost <= budget.remaining() && kept.take(*cost);
        taken[i] = taken[i] || has_room && budget.take(*cost);
    }
    for (i, cost) in costs.iter().enumerate().skip(1) {
        taken[i] = taken[i] || budget.take(*cost);
    }
    (taken, budget.used)
}

/// Facts relevant to `query`, best first, packed to the budget.
pub fn recall(
    store: &dyn GraphStore,
    query: &str,
    opts: &RecallOptions,
    embedder: Option<&dyn Embedder>,
) -> Result<Recall> {
    let wide = opts.limit.max(1) * 2;
    let mut by_id: HashMap<String, MemoryRec> = HashMap::new();
    let mut lists: Vec<(f64, Vec<String>)> = Vec::new();
    // Ids returned by the arms that depend on the query (keyword, entity, vector).
    // The recent arm is not one of them: it ranks, it does not admit.
    let mut eligible: HashSet<String> = HashSet::new();
    // Mass facts the query arms dropped, counted once each.
    let mut mass_ids: HashSet<String> = HashSet::new();
    let mut arm = |weight: f64, relevant: bool, facts: Vec<MemoryRec>, by_id: &mut HashMap<String, MemoryRec>| {
        let ids: Vec<String> = facts.iter().map(|m| m.id.clone()).collect();
        if relevant {
            eligible.extend(ids.iter().cloned());
        }
        for m in facts {
            by_id.entry(m.id.clone()).or_insert(m);
        }
        lists.push((weight, ids));
    };

    // Keyword arm. A mass fact matches through the huge `signals` text; drop it.
    // Fetch far wider than `wide`: neither mass facts nor the many commits that share a word may
    // take the slots of what is kept below.
    let fetch = (wide * 4).max(1000);
    let keyword: Vec<MemoryRec> = store
        .search_memories(query, fetch, false)?
        .into_iter()
        .map(|(m, _)| m)
        .collect();
    let keyword = without_mass(keyword, &mut mass_ids);

    // Entity arm: facts that mention the code the query is about.
    let start = starting_points(
        store,
        query,
        &SeedOptions {
            max_seeds: 5,
            ..SeedOptions::default()
        },
    )?;
    let mut request = Request::new(query, &start);
    let changed_a_named_file = |m: &MemoryRec| !opts.admit_recent_only && request.has_file_in(m);
    arm(1.0, true, best(wide, keyword, changed_a_named_file), &mut by_id);
    let mut node_ids: Vec<String> = start.seeds.iter().map(|s| s.hit.id.clone()).collect();
    node_ids.extend(start.seeds.iter().map(|s| argus_core::file_id(&s.hit.file_path)));
    node_ids.extend(start.files.iter().map(|path| argus_core::file_id(path)));
    node_ids.sort();
    node_ids.dedup();
    if !node_ids.is_empty() {
        let mentioning = damped(store.memories_mentioning(&node_ids, fetch)?, &mut mass_ids);
        arm(1.0, true, best(wide, mentioning, changed_a_named_file), &mut by_id);
    }

    // Commits that the request names. The words of a search have no digits, so neither a hash nor a
    // number leads to one.
    if request.may_name_one() {
        let commits = store.recent_memories(Some(memory_kind::EXPERIENCE), &["commit".to_string()], usize::MAX)?;
        arm(1.0, true, request.take_named(commits), &mut by_id);
    }

    // Recent arm, at half weight: being new is not being relevant.
    arm(
        0.5,
        false,
        store.recent_memories(None, &opts.tags, opts.limit.max(1))?,
        &mut by_id,
    );

    // Vector arm, when an embedder is plugged in and the table has vectors.
    if let Some(e) = embedder {
        if let Some(v) = e.embed(&[query.to_string()])?.into_iter().next() {
            let hits = store.vector_search(VectorTable::Memory, &v, wide, MIN_SIMILARITY)?;
            let ids: Vec<String> = hits.into_iter().map(|(id, _)| id).collect();
            let facts = store.get_memories(&ids)?;
            let order: HashMap<&str, usize> = ids.iter().enumerate().map(|(i, id)| (id.as_str(), i)).collect();
            let mut facts: Vec<MemoryRec> = facts.into_iter().filter(|m| m.expired_at == 0).collect();
            facts.sort_by_key(|m| order.get(m.id.as_str()).copied().unwrap_or(usize::MAX));
            arm(1.0, true, without_mass(facts, &mut mass_ids), &mut by_id);
        }
    }

    let keep = |m: &MemoryRec| {
        (opts.kinds.is_empty() || opts.kinds.contains(&m.kind))
            && (opts.tags.is_empty() || m.tags.iter().any(|t| opts.tags.contains(t)))
    };
    let fused: Vec<MemoryRec> = rrf(&lists, RRF_K)
        .into_iter()
        .filter_map(|(id, _)| by_id.remove(&id))
        .filter(keep)
        .collect();

    request.take_files(&fused);
    // The relevance floor: a fact no query-dependent arm returned is withheld, and so is a
    // commit the query is not about.
    let recency_only = fused.iter().filter(|m| !eligible.contains(&m.id)).count();
    let is_relevant = |m: &MemoryRec| eligible.contains(&m.id) && (!is_commit(m) || request.is_about(m));
    let fused: Vec<MemoryRec> = if opts.admit_recent_only {
        fused
    } else {
        fused.into_iter().filter(is_relevant).collect()
    };
    let mass_skipped = mass_ids.len();
    if fused.is_empty() {
        return Ok(Recall {
            recency_only,
            mass_skipped,
            ..Recall::default()
        });
    }

    // Rank-seeded score with small boosts, then the final order.
    let n = fused.len();
    let mut scored: Vec<Recalled> = fused
        .into_iter()
        .enumerate()
        .map(|(rank, memory)| {
            let base = if n > 1 {
                1.0 - 0.9 * rank as f64 / (n - 1) as f64
            } else {
                1.0
            };
            let score = base
                * (1.0 + 0.2 * (recency(memory.valid_at, opts.now) - 0.5))
                * (1.0 + 0.1 * (proof(memory.proof_count) - 0.5));
            Recalled { memory, score }
        })
        .collect();
    scored.sort_by(|a, b| b.score.total_cmp(&a.score).then(a.memory.id.cmp(&b.memory.id)));
    scored.sort_by_key(|item| !request.names(&item.memory));
    if !opts.admit_recent_only {
        let is_other = |item: &&Recalled| is_commit(&item.memory) && !request.names(&item.memory);
        let mut others: Vec<&Recalled> = scored.iter().filter(is_other).collect();
        // One whose title says what the request says goes before one that only changed a file that the
        // search found.
        others.sort_by_key(|item| !request.is_mostly_said_by(&item.memory));
        let left_out = others.into_iter().skip(MOST_COMMITS);
        let left_out: HashSet<String> = left_out.map(|item| item.memory.id.clone()).collect();
        scored.retain(|item| !left_out.contains(&item.memory.id));
    }

    let mut out = Recall {
        recency_only,
        mass_skipped,
        ..Recall::default()
    };
    let lines: Vec<String> = scored.iter().map(|item| fact_line(&item.memory)).collect();
    let costs: Vec<usize> = lines.iter().map(|line| count(line) + 1).collect();
    // A fact that is only new keeps no room, also where such facts are admitted.
    let known: Vec<bool> = scored
        .iter()
        .map(|item| item.memory.kind != memory_kind::EXPERIENCE && eligible.contains(&item.memory.id))
        .collect();
    let named = scored.iter().take_while(|item| request.names(&item.memory)).count();
    let (taken, used) = packed(&costs, &known, named, opts.budget);
    out.needed = used;
    for (((item, line), cost), taken) in scored.into_iter().zip(lines).zip(costs).zip(taken) {
        if !taken {
            out.omitted += 1;
            out.needed += cost;
            continue;
        }
        out.text.push_str(&line);
        out.text.push('\n');
        out.items.push(item);
    }
    out.tokens = count(&out.text);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn linked(id: &str, links: usize, valid_at: i64) -> MemoryRec {
        MemoryRec {
            id: id.into(),
            valid_at,
            links: (0..links).map(|i| format!("n{i}")).collect(),
            ..MemoryRec::default()
        }
    }

    fn order(found: Vec<(MemoryRec, i64)>) -> Vec<String> {
        damped(found, &mut HashSet::new()).into_iter().map(|m| m.id).collect()
    }

    #[test]
    fn a_commit_takes_no_slot_of_another_fact() {
        let ranked = ["git 1", "git 2", "a", "git 3", "b", "c"].map(|id| MemoryRec {
            source: id.split(' ').next().unwrap().into(),
            ..linked(id, 1, 0)
        });
        let ids: Vec<String> = best(2, ranked.to_vec(), |_| false).into_iter().map(|m| m.id).collect();
        assert_eq!(ids, ["git 1", "git 2", "a", "b"]);
        let ids = best(2, ranked.to_vec(), |m| m.id == "git 3").into_iter().map(|m| m.id);
        assert_eq!(ids.collect::<Vec<_>>(), ["git 1", "git 2", "a", "git 3", "b"]);
    }

    #[test]
    fn a_second_commit_that_is_named_goes_before_a_decision() {
        let (costs, known) = ([90, 80, 60, 60], [false, false, true, true]);
        assert_eq!(packed(&costs, &known, 2, 240).0, [true, true, true, false]);
        assert_eq!(packed(&costs, &known, 0, 240).0, [true, false, true, true]);
    }

    #[test]
    fn damping_ranks_by_shared_over_root_of_links() {
        // 2 shared of 2 links (1.41) beats 1 shared of 40 (0.16), whatever the age.
        let found = vec![(linked("b", 40, 900), 1), (linked("a", 2, 100), 2)];
        assert_eq!(order(found), ["a", "b"]);
        // Equal shared counts: the fact with fewer links wins.
        let found = vec![(linked("many", 9, 900), 2), (linked("few", 4, 100), 2)];
        assert_eq!(order(found), ["few", "many"]);
        // Equal scores: newest valid_at, then id, whatever the input order.
        let tied = || {
            vec![
                (linked("c", 4, 100), 2),
                (linked("b", 4, 200), 2),
                (linked("a", 4, 200), 2),
            ]
        };
        let mut reversed = tied();
        reversed.reverse();
        assert_eq!(order(tied()), ["a", "b", "c"]);
        assert_eq!(order(reversed), ["a", "b", "c"]);
        // A fact with no live links does not divide by zero.
        assert_eq!(order(vec![(linked("z", 0, 1), 1)]), ["z"]);
    }

    #[test]
    fn mass_facts_are_dropped_and_counted_once() {
        let mut mass = HashSet::new();
        let big = linked("big", MASS_LINKS + 1, 1);
        let edge = linked("edge", MASS_LINKS, 1);
        let kept = damped(vec![(big.clone(), 3), (edge.clone(), 1)], &mut mass);
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].id, "edge", "exactly MASS_LINKS links is not mass");
        let kept = without_mass(vec![big, edge], &mut mass);
        assert_eq!(kept.len(), 1);
        assert_eq!(mass.len(), 1, "the same fact in two arms counts once");
    }

    #[test]
    fn boosts_and_dates() {
        assert_eq!(recency(1000, 1000), 1.0);
        assert!((recency(0, 365 * 86_400) - 0.1).abs() < 1e-9);
        assert_eq!(recency(2000, 1000), 1.0, "a fact dated in the future is not penalised");
        assert_eq!(proof(1), 0.5);
        assert!(proof(20) > proof(2) && proof(1_000_000) <= 1.0);
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(1_794_441_600), "2026-11-12");
        assert_eq!(date(951_782_400), "2000-02-29");
    }

    #[test]
    fn fact_lines_are_compact() {
        let m = MemoryRec {
            kind: "decision".into(),
            text: "Use pnpm in web_gateway".into(),
            key: "web_gateway.package-manager".into(),
            valid_at: 1_794_441_600,
            proof_count: 3,
            ..MemoryRec::default()
        };
        assert_eq!(
            fact_line(&m),
            "- [decision] Use pnpm in web_gateway (web_gateway.package-manager; 2026-11-12; x3)"
        );
        let bare = MemoryRec {
            kind: "world".into(),
            text: "t".into(),
            proof_count: 1,
            ..MemoryRec::default()
        };
        assert_eq!(fact_line(&bare), "- [world] t (1970-01-01)");
        let of_a_branch = MemoryRec {
            tags: vec!["api".into(), "branch:argus/1-fix".into()],
            ..bare
        };
        assert_eq!(fact_line(&of_a_branch), "- [world] t (branch argus/1-fix; 1970-01-01)");
    }
}
