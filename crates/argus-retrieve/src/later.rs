//! Each definition of a function that is written more than once: an overload, the setter of a
//! property, the same for another system. The graph has one symbol with the lines of the first,
//! so who asks what is around a line needs the lines of the others too.

use crate::definitions::{of_facts, Lines};
use anyhow::Result;
use argus_core::{fact, NodeRec};
use argus_store::GraphStore;
use std::collections::HashMap;

/// The lines of the later definitions, by the id of the symbol.
pub struct Later(HashMap<String, Vec<Lines>>);

impl Later {
    pub fn read(store: &dyn GraphStore) -> Result<Self> {
        Ok(Self(of_facts(store.facts_of_kind(fact::DEFINITIONS)?)))
    }

    /// `things`, and behind them each later definition of one: the same thing at other lines.
    pub fn with(&self, mut things: Vec<NodeRec>) -> Vec<NodeRec> {
        let mut later = Vec::new();
        for thing in &things {
            for (start_line, end_line) in self.0.get(&thing.id).into_iter().flatten() {
                later.push(NodeRec {
                    start_line: *start_line,
                    end_line: *end_line,
                    ..thing.clone()
                });
            }
        }
        things.append(&mut later);
        things
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use argus_core::{kind, NodeLabel};

    #[test]
    fn a_function_stands_at_each_of_its_definitions() {
        let at = |id: &str, start_line: i64, end_line: i64| NodeRec {
            start_line,
            end_line,
            ..NodeRec::bare(id, NodeLabel::Symbol, id, id, kind::FUNCTION)
        };
        let later = Later(HashMap::from([("getenv".to_string(), vec![(4, 4), (7, 12)])]));
        let all = later.with(vec![at("getenv", 1, 1), at("main", 14, 20)]);
        let all: Vec<(&str, i64, i64)> = all.iter().map(|n| (n.id.as_str(), n.start_line, n.end_line)).collect();
        assert_eq!(
            all,
            [("getenv", 1, 1), ("main", 14, 20), ("getenv", 4, 4), ("getenv", 7, 12)]
        );
    }
}
