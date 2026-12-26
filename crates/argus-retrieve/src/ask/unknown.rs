//! A name that nothing in the graph has: what the question may have meant.

use super::{candidate, kinds_of, Answer, Asking, Candidate, Refused};
use crate::close;
use crate::names::{clean_target, meanings};
use crate::users::users;
use anyhow::Result;
use argus_core::{kind, split_words, Hit, NodeLabel, NodeRec};
use std::cmp::Reverse;
use std::collections::HashSet;
use NodeLabel::{ApiEndpoint, DbTable, File, Queue, Repository, Service, Symbol};

use super::forms::{Hint, Name};

/// Things offered in place of a name that nothing has, at most.
const OFFERED: usize = 5;
/// Things that a search for the words of a name gives, of which those with most of them are taken.
const SEARCHED: usize = 20;

impl Asking<'_> {
    /// The answer to a name that is something else than the question says: `class Payable`,
    /// which is an interface.
    pub(super) fn called_otherwise(&self, name: &Name, labels: &[NodeLabel]) -> Result<Option<Answer>> {
        if name.hint.is_none() {
            return Ok(None);
        }
        let is_text = |n: &NodeRec| matches!(n.kind.as_str(), kind::DOCUMENT | kind::SECTION);
        let mut there = meanings(self.store, &name.text)?;
        there.retain(|n| labels.contains(&n.label));
        if there.iter().any(|n| !is_text(n)) {
            there.retain(|n| !is_text(n));
        }
        let reason = || {
            format!(
                "`{}` is {}, and not what the question calls it. Ask again without that word.",
                name.text,
                kinds_of(&there)
            )
        };
        Ok((!there.is_empty()).then(|| without_forms(reason(), &there)))
    }

    /// The answer to a name of a table, a queue, a service or an endpoint that the graph does
    /// not have: those of its kind that are close. `None` when the question does not say that
    /// the name is one of these.
    pub(super) fn close_of_its_kind(&self, name: &Name, labels: &[NodeLabel]) -> Result<Option<Answer>> {
        let is_no_code = |l: &NodeLabel| !matches!(l, Symbol | File);
        let kinds = match &name.hint {
            Some(Hint::Label(l)) if is_no_code(l) => vec![*l],
            None if close::is_route(&name.text) => vec![ApiEndpoint],
            None if labels.iter().all(is_no_code) => labels.to_vec(),
            _ => return Ok(None),
        };
        let near = close::of_kinds(self.store, &name.text, &kinds)?;
        let mut reason = format!("The graph has no {} `{}`.", one_of(&kinds), name.text);
        reason.push_str(self.can_be_missing());
        reason.push_str(match near.is_empty() {
            true => " No name is close to it.",
            false => " Names that are close are listed.",
        });
        Ok(Some(without_forms(reason, &near)))
    }

    /// What can be asked about and is called nearly so: first what a slip of the finger made
    /// this name of, then what begins like it, and at last what has most of its words
    /// (`order_create` for `create_order`).
    pub(super) fn close_things(&self, name: &Name, labels: &[NodeLabel]) -> Result<Vec<Candidate>> {
        let text = clean_target(&name.text).text;
        let last = text.rsplit(['.', ':', '/']).next().unwrap_or(&text);
        let mut near: Vec<String> = Vec::new();
        for close in self.close_names(last) {
            near.extend(self.most_used_first(&close)?);
        }
        if name.hint.is_none() {
            let mut kinds = labels.to_vec();
            kinds.retain(|l| matches!(l, DbTable | Queue | Service));
            near.extend(close::by_a_slip(self.store, &text, &kinds)?.into_iter().map(|n| n.id));
        }
        near.extend(self.store.find_prefix(last, OFFERED)?.into_iter().map(|h| h.id));
        if near.is_empty() {
            let words = split_words(last);
            let has_most = |h: &Hit| {
                let there = split_words(&h.name);
                2 * words.iter().filter(|w| there.contains(w)).count() > words.len()
            };
            let found = self.store.search(last, SEARCHED)?.into_iter().filter(has_most);
            near.extend(found.map(|h| h.id));
        }
        let nodes = self.nodes(near.clone())?;
        let mut told = HashSet::new();
        let near = near.iter().filter(|id| told.insert(id.as_str()));
        let near = near
            .filter_map(|id| nodes.get(id))
            .filter(|n| labels.contains(&n.label));
        Ok(near.take(OFFERED).map(candidate).collect())
    }

    /// The ids of the symbols of this name, the most used first.
    fn most_used_first(&self, name: &str) -> Result<Vec<String>> {
        let ids: Vec<String> = self.store.find(name)?.into_iter().map(|h| h.id).collect();
        let things = self.store.nodes(&ids)?;
        let users = users(self.store, &things)?;
        let mut order: Vec<_> = things.iter().zip(&users).collect();
        order.sort_by_key(|(n, users)| (Reverse(users.weight()), &n.qualified_name, &n.id));
        Ok(order.into_iter().map(|(n, _)| n.id.clone()).collect())
    }
}

/// The question is a good one, only its name is not: no other forms are named.
fn without_forms(reason: String, offered: &[NodeRec]) -> Answer {
    Answer::Refused(Refused {
        answered: false,
        reason,
        forms: Vec::new(),
        candidates: offered.iter().take(OFFERED).map(candidate).collect(),
    })
}

/// `table or queue`.
fn one_of(kinds: &[NodeLabel]) -> String {
    let word = |l: &NodeLabel| match l {
        DbTable => "table",
        Queue => "queue",
        Service => "service",
        ApiEndpoint => "endpoint",
        Repository => "repository",
        File => "file",
        Symbol => "symbol",
    };
    kinds.iter().map(word).collect::<Vec<&str>>().join(" or ")
}
