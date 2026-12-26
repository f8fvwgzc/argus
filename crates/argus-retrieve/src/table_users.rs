//! Who writes a table and who reads it: production code only, those first whose link is
//! certain, and in the words of one line.

use crate::names::display_name;
use crate::roles::{Place, Roles};
use anyhow::Result;
use argus_core::schema::Table;
use argus_core::words::stem;
use argus_core::{method, split_words, Direction, EdgeType, NodeLabel, NodeRec};
use argus_store::GraphStore;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

/// How many are named.
const SHOWN: usize = 3;
/// In the names of functions that remove what is in a table.
const REMOVING: [&str; 7] = ["clean", "cleanup", "clear", "delete", "purge", "remove", "reset"];

pub(crate) struct User {
    pub node: NodeRec,
    is_certain: bool,
}

impl User {
    /// By its name it only removes rows, which says little about what is in them.
    pub fn removes(&self) -> bool {
        removes(&self.node)
    }
}

fn removes(n: &NodeRec) -> bool {
    split_words(&n.name).iter().any(|w| REMOVING.contains(&w.as_str()))
}

/// The likeliest to be looked for come first.
#[derive(Default)]
pub(crate) struct TableUsers {
    pub writers: Vec<User>,
    pub readers: Vec<User>,
}

impl TableUsers {
    /// Of a table and its id in the graph.
    pub fn of(store: &dyn GraphStore, id: &str, table: &Table) -> Result<TableUsers> {
        let kinds = [EdgeType::WritesTo, EdgeType::ReadsFrom];
        // id -> whether one link says so for certain, for each of the two kinds.
        let mut found: [BTreeMap<String, bool>; 2] = Default::default();
        for e in store.edges(&[id.to_string()], &kinds, Direction::In)? {
            if e.method != method::UNRESOLVED {
                let users = &mut found[usize::from(e.edge_type == EdgeType::ReadsFrom)];
                *users.entry(e.from).or_insert(false) |= e.method == method::STATIC;
            }
        }
        if found.iter().all(BTreeMap::is_empty) {
            return Ok(TableUsers::default());
        }
        let roles = Roles::read(store)?;
        let ids: BTreeSet<&String> = found.iter().flat_map(BTreeMap::keys).collect();
        let ids: Vec<String> = ids.into_iter().cloned().collect();
        let mut nodes = store.nodes(&ids)?;
        // The class that stands for the table is no code that uses it.
        let is_model = |n: &NodeRec| {
            let mut models = table.models.iter();
            models.any(|m| (&m.file, m.line) == (&n.file_path, n.start_line))
        };
        nodes.retain(|n| n.label == NodeLabel::Symbol && !n.is_test && roles.place(n) == Place::First && !is_model(n));
        let metrics = store.metrics(&ids).unwrap_or_default().into_iter();
        let degrees: BTreeMap<String, i64> = metrics.map(|m| (m.id, m.degree)).collect();
        // `update_order` says more of a table `orders` than `_upgrade` of a migration.
        let words = |text: &str| -> BTreeSet<String> { split_words(text).iter().map(|w| stem(w)).collect() };
        let of_table = words(&table.name);
        let place = |n: &NodeRec| (n.file_path.clone(), n.start_line, n.id.clone());
        nodes.sort_by_cached_key(|n| {
            let own = words(&display_name(n));
            let degree = degrees.get(&n.id).copied().unwrap_or(0);
            (
                removes(n),
                Reverse(own.intersection(&of_table).count()),
                Reverse(degree),
                place(n),
            )
        });
        let [writers, readers] = found.map(|users| {
            let user = |n: &NodeRec| {
                Some(User {
                    is_certain: *users.get(&n.id)?,
                    node: n.clone(),
                })
            };
            let mut users: Vec<User> = nodes.iter().filter_map(user).collect();
            users.sort_by_key(|u| !u.is_certain);
            users
        });
        Ok(TableUsers { writers, readers })
    }

    /// `, written by Orders.save, read by Orders.get, .count and 2 more`: what stands behind
    /// a table. "" when nobody is known.
    pub fn told(&self) -> String {
        let parts = [told("written by", &self.writers), told("read by", &self.readers)];
        parts.concat()
    }
}

/// `, written by a, b, maybe by c and 4 more`.
fn told(verb: &str, users: &[User]) -> String {
    let certain = users.iter().take_while(|u| u.is_certain).count();
    let (sure, maybe) = users.split_at(certain);
    let mut out = String::new();
    if !sure.is_empty() {
        out.push_str(&format!(", {verb} {}", some_of(sure, SHOWN)));
    }
    let room = SHOWN.saturating_sub(sure.len());
    match (sure.is_empty(), maybe.len()) {
        (_, 0) => {}
        (true, _) => out.push_str(&format!(", maybe {verb} {}", some_of(maybe, room))),
        (false, more) if room == 0 => out.push_str(&format!(", maybe by {more} more")),
        (false, _) => out.push_str(&format!(", maybe by {}", some_of(maybe, room))),
    }
    out
}

/// `Orders.get, .count and 2 more`: the owner is not said twice.
fn some_of(users: &[User], shown: usize) -> String {
    let mut names: Vec<String> = Vec::new();
    let mut before = String::new();
    for user in users.iter().take(shown) {
        let name = display_name(&user.node);
        let (owner, last) = name.rsplit_once('.').unwrap_or(("", &name));
        names.push(match !owner.is_empty() && owner == before {
            true => format!(".{last}"),
            false => name.clone(),
        });
        before = owner.to_string();
    }
    let more = users.len().saturating_sub(shown);
    let more = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    names.join(", ") + &more
}

#[cfg(test)]
mod tests {
    use super::*;
    use argus_core::kind;

    fn user(name: &str, is_certain: bool) -> User {
        let node = NodeRec::bare(name, NodeLabel::Symbol, name, name, kind::METHOD);
        User { node, is_certain }
    }

    #[test]
    fn what_is_certain_comes_first_and_the_rest_is_a_maybe() {
        let users = |sure: &[&str], maybe: &[&str]| -> Vec<User> {
            let sure = sure.iter().map(|name| user(name, true));
            sure.chain(maybe.iter().map(|name| user(name, false))).collect()
        };
        for (sure, maybe, want) in [
            (&[][..], &[][..], ""),
            (&["Orders.save"], &[], ", written by Orders.save"),
            (
                &["Orders.a", "Orders.b", "c", "d", "e"],
                &[],
                ", written by Orders.a, .b, c and 2 more",
            ),
            (&["a"], &["b", "c", "d"], ", written by a, maybe by b, c and 1 more"),
            (&["a", "b", "c"], &["d"], ", written by a, b, c, maybe by 1 more"),
            (&[], &["a", "b", "c", "d"], ", maybe written by a, b, c and 1 more"),
        ] {
            assert_eq!(told("written by", &users(sure, maybe)), want);
        }
    }
}
