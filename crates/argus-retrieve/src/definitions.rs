//! Functions that are written more than once under one name: overloads, code for
//! two systems, a property and its setter. The graph has one symbol for them
//! with the lines of the first ([`fact::DEFINITIONS`]), and who changes one has
//! to know the others.

use argus_core::{fact, FactSite, NodeRec};
use argus_store::GraphStore;
use std::cmp::Reverse;
use std::collections::HashMap;

/// Definitions besides the first that are shown with their source.
const WITH_SOURCE: usize = 2;
/// Definitions besides the first whose lines are named.
const NAMED: usize = 8;

/// The first and the last line of a definition.
pub type Lines = (i64, i64);

/// The lines of the further definitions of each symbol that has some.
pub(crate) fn others(store: &dyn GraphStore, ids: &[String]) -> HashMap<String, Vec<Lines>> {
    of_facts(store.facts_of(ids, fact::DEFINITIONS).unwrap_or_default())
}

pub(crate) fn of_facts(facts: Vec<FactSite>) -> HashMap<String, Vec<Lines>> {
    let numbers = |lines: &str| {
        let (from, to) = lines.split_once('-')?;
        Some((from.parse().ok()?, to.parse().ok()?))
    };
    let is_one = |f: &FactSite| f.kind == fact::DEFINITIONS;
    let of_fact = facts.into_iter().filter(is_one).map(|f| {
        let lines = f.detail.split(' ').filter_map(numbers).collect();
        (f.symbol_id, lines)
    });
    of_fact
        .filter(|(_, lines): &(_, Vec<Lines>)| !lines.is_empty())
        .collect()
}

/// `  (also defined at 24-40, 45)`, for the line that names a symbol.
pub fn named(others: &[Lines]) -> String {
    if others.is_empty() {
        return String::new();
    }
    let lines = |(from, to): &Lines| match from == to {
        true => from.to_string(),
        false => format!("{from}-{to}"),
    };
    let first: Vec<String> = others.iter().take(NAMED).map(lines).collect();
    let more = if others.len() > NAMED { ", ..." } else { "" };
    format!("  (also defined at {}{more})", first.join(", "))
}

/// `n` at the lines of the others that say the most, the longest ones: the
/// short ones only pass a call on. Each has an id of its own, so that a session
/// remembers which of them it received.
pub(crate) fn with_source(n: &NodeRec, others: &[Lines]) -> Vec<NodeRec> {
    let mut longest: Vec<(usize, &Lines)> = others.iter().enumerate().collect();
    longest.sort_by_key(|(_, (from, to))| Reverse(to - from));
    longest.truncate(WITH_SOURCE);
    longest.sort_unstable();
    let at = |(nth, (start_line, end_line)): (usize, &Lines)| NodeRec {
        id: format!("{}#{}", n.id, nth + 2),
        start_line: *start_line,
        end_line: *end_line,
        ..n.clone()
    };
    longest.into_iter().map(at).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use argus_core::{kind, NodeLabel};

    #[test]
    fn the_longest_ones_are_shown_in_the_order_of_their_lines() {
        let n = NodeRec::bare("a", NodeLabel::Symbol, "f", "shop.f", kind::FUNCTION);
        let shown = with_source(&n, &[(4, 4), (6, 20), (22, 22), (24, 50)]);
        let shown: Vec<_> = shown
            .iter()
            .map(|n| (n.id.as_str(), n.start_line, n.end_line))
            .collect();
        assert_eq!(shown, [("a#3", 6, 20), ("a#5", 24, 50)]);
        assert!(with_source(&n, &[]).is_empty());
    }

    #[test]
    fn the_lines_are_named_as_far_as_they_are_few() {
        assert_eq!(named(&[]), "");
        assert_eq!(named(&[(24, 40), (45, 45)]), "  (also defined at 24-40, 45)");
        let many: Vec<Lines> = (1..=9).map(|n| (n, n)).collect();
        assert_eq!(named(&many), "  (also defined at 1, 2, 3, 4, 5, 6, 7, 8, ...)");
    }
}
