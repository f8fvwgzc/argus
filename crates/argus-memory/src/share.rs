//! What one checkout of a project learned is known in all of them. Each
//! checkout has a graph of its own, as its code differs; its facts do not stay
//! in it: a decision made while working on an issue is for the next one too.

use crate::dedup::same_fact;
use crate::retain::{close, entity_links, with_key};
use anyhow::Result;
use argus_core::MemoryRec;
use argus_store::GraphStore;
use std::collections::HashSet;

/// Facts read of one graph, at most, the newest first.
const FACTS_MAX: usize = 20_000;

/// The facts of a graph that its project should know: those that are current,
/// but for the commits, which every checkout reads from its own branch.
pub fn facts_to_share(store: &dyn GraphStore) -> Result<Vec<MemoryRec>> {
    let mut facts = store.recent_memories(None, &[], FACTS_MAX)?;
    facts.retain(|fact| fact.source != crate::history::SOURCE);
    Ok(facts)
}

/// Add the facts another checkout has and this one lacks, and say how many
/// those were. One that is known here in other words stays as it is, and so
/// does a newer one with the same key.
pub fn learn(store: &dyn GraphStore, facts: &[MemoryRec], now: i64) -> Result<usize> {
    let ids: Vec<String> = facts.iter().map(|fact| fact.id.clone()).collect();
    let known: HashSet<String> = store.get_memories(&ids)?.into_iter().map(|fact| fact.id).collect();
    let mut learned = 0;
    for fact in facts.iter().filter(|fact| !known.contains(&fact.id)) {
        let same_key = with_key(store, &fact.key)?;
        // The id decides between two of one second, so all checkouts agree.
        let age = |fact: &MemoryRec| (fact.valid_at, fact.id.clone());
        let mut alike = store
            .search_memories(&fact.text, 20, false)?
            .into_iter()
            .map(|(m, _)| m);
        if same_key
            .iter()
            .any(|old| age(old) > age(fact) || same_fact(&fact.text, &old.text))
            || alike.any(|old| old.kind == fact.kind && same_fact(&fact.text, &old.text))
        {
            continue;
        }
        close(store, same_key, fact.valid_at, now)?;
        let links = entity_links(store, &fact.text)?;
        store.put_memory(&MemoryRec { links, ..fact.clone() })?;
        learned += 1;
    }
    Ok(learned)
}
