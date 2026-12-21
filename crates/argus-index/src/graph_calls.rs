//! Cypher that a program gives to the driver of a graph database: Neo4j and
//! Memgraph through their drivers, Kuzu, LadybugDB and FalkorDB. The language
//! readers find the call and the string it is given; this says what the string
//! reads and writes, as facts of the function that gives it.
//!
//! A string gives a fact only when [`is_cypher`] takes it and it goes to a call
//! of a driver in a file that uses that driver. SQL, a sentence and a string that
//! no driver gets give nothing. Such a fact names the label (`:User`) or the
//! relationship type (`[:FOLLOWS]`) as its table, with [`described::SURE`]: the
//! one a file describes where there is one, and a table of its own where none
//! does.

use crate::cypher::{cypher_uses, is_cypher};
use crate::facts::{fact_site, Piece};
use argus_core::{described, fact, FactSite};

/// The name of the parameter that stands for a part of a string that the
/// program puts in, so that a label it touches is one the program makes, and is
/// not given (`MATCH (n:${label})`).
const HOLE: &str = "__argus_hole";

/// The text of a string for the reader of Cypher, with each part that the
/// program puts in as a parameter.
pub(crate) fn cypher_text(pieces: &[Piece]) -> String {
    let mut out = String::new();
    for piece in pieces {
        match piece {
            Piece::Text(text) => out.push_str(text),
            Piece::Hole(_) => {
                out.push('$');
                out.push_str(HOLE);
            }
        }
    }
    out
}

/// The labels and relationship types a string reads and writes, `true` for a
/// write, when the string is Cypher; `None` when it is not. A name in backticks
/// that a part the program puts in is in (`` :`${label}` ``) is none of them.
pub(crate) fn graph_uses(pieces: &[Piece]) -> Option<Vec<(String, bool)>> {
    let text = cypher_text(pieces);
    if !is_cypher(&text) {
        return None;
    }
    let mut uses = cypher_uses(&text);
    uses.retain(|(name, _)| !name.contains(HOLE));
    Some(uses)
}

/// The facts of a string that a driver of a graph database is given, on the
/// symbol `symbol_id` that gives it, at `lines`. `literal` is false where the
/// reader does not know that it is this string and no other one.
pub(crate) fn graph_facts(
    path: &str,
    symbol_id: &str,
    uses: &[(String, bool)],
    lines: (i64, i64),
    literal: bool,
) -> Vec<FactSite> {
    let fact = |(name, write): &(String, bool)| {
        let kind = if *write { fact::DB_WRITE } else { fact::DB_READ };
        fact_site(path, symbol_id, kind, name, described::SURE, lines, literal)
    };
    uses.iter().map(fact).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(text: &str) -> Vec<Piece> {
        vec![Piece::Text(text.to_string())]
    }

    #[test]
    fn a_query_gives_its_labels_and_types() {
        assert_eq!(
            graph_uses(&text("MATCH (u:User)-[:FOLLOWS]->(f:User) RETURN f")),
            Some(vec![(":User".to_string(), false), ("[:FOLLOWS]".to_string(), false)])
        );
        assert_eq!(
            graph_uses(&text("MERGE (m:Movie {title: $title})")),
            Some(vec![(":Movie".to_string(), true)])
        );
    }

    #[test]
    fn sql_and_sentences_are_no_cypher() {
        assert_eq!(graph_uses(&text("SELECT * FROM users")), None);
        assert_eq!(
            graph_uses(&text("MERGE INTO items USING staged ON items.id = staged.id")),
            None
        );
        assert_eq!(graph_uses(&text("Match the users to their accounts")), None);
        assert_eq!(graph_uses(&text("users")), None);
    }

    #[test]
    fn a_label_that_the_program_puts_in_is_left_out() {
        let pieces = vec![
            Piece::Text("MATCH (n:".to_string()),
            Piece::Hole("label".to_string()),
            Piece::Text(")-[:OWNS]->(d:Document {id: ".to_string()),
            Piece::Hole("id".to_string()),
            Piece::Text("}) RETURN d".to_string()),
        ];
        assert_eq!(
            graph_uses(&pieces),
            Some(vec![("[:OWNS]".to_string(), false), (":Document".to_string(), false)])
        );
        let pieces = vec![
            Piece::Text("MATCH (n:User".to_string()),
            Piece::Hole("suffix".to_string()),
            Piece::Text(") RETURN n".to_string()),
        ];
        assert_eq!(graph_uses(&pieces), Some(Vec::new()));
        // In backticks, as programs write a label they put in to keep it whole.
        let pieces = vec![
            Piece::Text("MATCH (n:`".to_string()),
            Piece::Hole("label".to_string()),
            Piece::Text("`)-[:`HAS ".to_string()),
            Piece::Hole("kind".to_string()),
            Piece::Text("`]->(i:Item) RETURN i".to_string()),
        ];
        assert_eq!(graph_uses(&pieces), Some(vec![(":Item".to_string(), false)]));
        // A query that starts with what the program puts in is none that is seen.
        let pieces = vec![
            Piece::Hole("verb".to_string()),
            Piece::Text(" (n:User) RETURN n".to_string()),
        ];
        assert_eq!(graph_uses(&pieces), None);
    }

    #[test]
    fn each_use_is_a_sure_fact_of_the_function() {
        let uses = vec![(":User".to_string(), false), ("[:FOLLOWS]".to_string(), true)];
        let facts = graph_facts("src/graph.ts", "f1", &uses, (3, 4), true);
        let shown: Vec<(&str, &str, &str, bool, i64)> = facts
            .iter()
            .map(|f| (f.kind.as_str(), f.key.as_str(), f.detail.as_str(), f.literal, f.line))
            .collect();
        assert_eq!(
            shown,
            [
                (fact::DB_READ, ":User", described::SURE, true, 3),
                (fact::DB_WRITE, "[:FOLLOWS]", described::SURE, true, 3),
            ]
        );
        assert!(facts.iter().all(|f| f.symbol_id == "f1" && f.end_line == 4));
    }
}
