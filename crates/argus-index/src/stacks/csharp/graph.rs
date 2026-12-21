//! Cypher, where the driver of Neo4j runs it (`session.RunAsync("MATCH ...")`,
//! `driver.ExecutableQuery("...")`), and the clauses of a query of Neo4jClient
//! (`client.Cypher.Match("(u:User)").Return(...)`), each fragment the clause its
//! method names. A label is read or written by the method around the call.

use super::strings::name_and_class;
use super::syntax::{Args, Chain, Link, Type};
use super::walk::Reader;
use crate::facts::{push_text, Piece};
use crate::graph_calls::{graph_facts, graph_uses};
use tree_sitter::Node;

/// Methods of the driver's sessions, transactions and driver that take a query.
/// Each also has a form that ends in `Async`.
const RUNS: &[&str] = &["Run", "ExecutableQuery"];

/// The clause that a method of Neo4jClient's query writes.
fn clause(method: &str) -> Option<&'static str> {
    Some(match method {
        "Match" => "MATCH",
        "OptionalMatch" => "OPTIONAL MATCH",
        "Create" => "CREATE",
        "CreateUnique" => "CREATE",
        "Merge" => "MERGE",
        "OnCreate" => "ON CREATE",
        "OnMatch" => "ON MATCH",
        "Set" => "SET",
        "Remove" => "REMOVE",
        "Delete" => "DELETE",
        "DetachDelete" => "DETACH DELETE",
        "Where" => "WHERE",
        "AndWhere" => "AND",
        "OrWhere" => "OR",
        "With" => "WITH",
        "Unwind" => "UNWIND",
        "Return" => "RETURN",
        "ReturnDistinct" => "RETURN DISTINCT",
        "OrderBy" => "ORDER BY",
        "OrderByDescending" => "ORDER BY",
        "Skip" => "SKIP",
        "Limit" => "LIMIT",
        "Union" => "UNION",
        "UnionAll" => "UNION ALL",
        _ => return None,
    })
}

impl<'a> Reader<'_, 'a> {
    /// Cypher in a chain of calls. True when it was some.
    pub(super) fn graph_chain(&mut self, chain: &Chain<'a>) -> bool {
        let mut found = false;
        if self.words.neo4j {
            for link in &chain.links {
                let name = link.name.strip_suffix("Async").unwrap_or(link.name);
                if RUNS.contains(&name) {
                    found |= self.driver_query(link);
                }
            }
        }
        if self.words.neo4j_client {
            found |= self.fluent_query(chain);
        }
        found
    }

    /// `session.RunAsync("MATCH ...", parameters)`: the first argument, also as
    /// the text of the driver's `new Query("MATCH ...", parameters)`.
    fn driver_query(&mut self, link: &Link<'a>) -> bool {
        let Some(mut value) = link.arg("query", 0).or_else(|| link.arg("cypher", 0)) else {
            return false;
        };
        if value.kind() == "object_creation_expression" {
            let ty = value.child_by_field_name("type").map(|t| Type::of(self.src, t).name);
            let args = value.child_by_field_name("arguments").filter(|_| ty == Some("Query"));
            let Some(text) = args.and_then(|list| Args::of(self.src, list).get("text", 0)) else {
                return false;
            };
            value = text;
        }
        let Some(text) = self.query_text(value) else {
            return false;
        };
        self.cypher_facts(text, value)
    }

    /// `client.Cypher.Match("(u:User)").Where("u.id = $id").Set("u.name = $name")`:
    /// the clauses behind `Cypher`, one after the other. A clause whose argument
    /// is no text (`Return(u => u.As<User>())`) is left out.
    fn fluent_query(&mut self, chain: &Chain<'a>) -> bool {
        let Some(start) = chain.links.iter().position(|l| l.name == "Cypher" && !l.is_call()) else {
            return false;
        };
        let mut whole = Query {
            pieces: Vec::new(),
            certain: true,
            nodes: Vec::new(),
        };
        for link in &chain.links[start + 1..] {
            let (Some(words), Some(args)) = (clause(link.name), link.args.as_ref()) else {
                continue;
            };
            let parts: Option<Vec<Query>> = args.0.iter().map(|(_, v)| self.query_text(*v)).collect();
            let Some(parts) = parts.filter(|p| !p.is_empty()) else {
                continue;
            };
            push_text(&mut whole.pieces, &format!("{words} "));
            for (i, part) in parts.into_iter().enumerate() {
                if i > 0 {
                    push_text(&mut whole.pieces, ", ");
                }
                whole.certain &= part.certain;
                whole.nodes.extend(part.nodes);
                for piece in part.pieces {
                    match piece {
                        Piece::Text(text) => push_text(&mut whole.pieces, &text),
                        hole => whole.pieces.push(hole),
                    }
                }
            }
            push_text(&mut whole.pieces, "\n");
        }
        let at = chain.links[start].node;
        self.cypher_facts(whole, at)
    }

    /// The text of a query: written there, or held by a constant or a variable.
    /// `None` when it is no text.
    fn query_text(&self, value: Node<'a>) -> Option<Query> {
        if name_and_class(self.src, value).is_some() {
            let held = self.constant_text(value, 0)?;
            return Some(Query {
                pieces: held.pieces.clone(),
                certain: held.certain,
                nodes: Vec::new(),
            });
        }
        let text = self.fixed_text_of(value);
        text.is_text.then_some(Query {
            pieces: text.pieces,
            certain: text.certain,
            nodes: text.nodes,
        })
    }

    /// The facts of a query, at `at`. True when it was Cypher.
    fn cypher_facts(&mut self, query: Query, at: Node<'a>) -> bool {
        let Some(uses) = graph_uses(&query.pieces) else {
            return false;
        };
        // Cypher is no SQL.
        self.seen.extend(query.nodes);
        let lines = self.src.lines(at);
        let facts = graph_facts(self.src.path, self.frame().symbol, &uses, lines, query.certain);
        self.found.facts.extend(facts);
        true
    }
}

/// The text of a query, taken apart.
struct Query {
    pieces: Vec<Piece>,
    /// Every part is written in this file and can have no other value.
    certain: bool,
    /// The nodes it was read from.
    nodes: Vec<usize>,
}
