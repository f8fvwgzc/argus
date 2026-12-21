//! Cypher in strings: what neo4rs, kuzu and lbug (LadybugDB) are given to run.
//! A label or a relationship type is read or written by the function that gives
//! the query; what a text of Kuzu says about its tables (`CREATE NODE TABLE`) is
//! a statement about the schema ([`statements`]).

use super::text::For;
use super::tree::{last_segment, At};
use super::{File, Out};
use crate::cypher::{cypher_schema, cypher_uses, is_cypher};
use crate::ddl;
use crate::graph_calls::graph_uses;
use argus_core::{described, fact};
use std::collections::HashSet;

/// Crates of graph databases that take Cypher.
pub(super) const GRAPH_CRATES: &[&str] = &["kuzu", "lbug", "neo4rs"];

/// Methods of `Graph` and `Txn` of neo4rs that run the query they are given.
fn neo4rs_runs(name: &str) -> bool {
    matches!(name, "run" | "execute" | "run_queries" | "execute_on" | "run_on")
}

/// Methods of `Connection` of kuzu and lbug that take a query.
fn kuzu_runs(name: &str) -> bool {
    matches!(name, "query" | "prepare")
}

/// Reads every query the file gives to one of these crates.
pub(super) fn read(file: &File, out: &mut Out) {
    let tree = file.tree;
    for at in given(file) {
        let Some(text) = file.strings.of(at, For::Key) else {
            continue;
        };
        let Some(uses) = graph_uses(&text.pieces) else {
            continue;
        };
        let lines = tree.get(at).lines;
        for (name, write) in uses {
            let kind = if write { fact::DB_WRITE } else { fact::DB_READ };
            out.fact(file, lines, kind, &name, described::SURE, true);
        }
    }
}

/// What the file gives one of these crates to run, in the order it is written:
/// the argument of neo4rs's `query(...)`, the query given to `run` and `execute`
/// of its graph and transactions, each one of a list given to `run_queries`, and
/// what `query` and `prepare` of a connection of kuzu or lbug are given. Each is
/// looked at behind `&` and parentheses.
pub(super) fn given(file: &File) -> Vec<At> {
    let neo4rs = file.names.mentions(&["neo4rs"]);
    let kuzu = file.names.mentions(&["kuzu", "lbug"]);
    if !neo4rs && !kuzu {
        return Vec::new();
    }
    let tree = file.tree;
    let mut given = HashSet::new();
    for chain in &file.chains {
        if neo4rs && makes_query(file, chain.base) {
            let first = tree.arguments(chain.base).first().map(|a| tree.strip(*a));
            given.extend(first);
        }
        for step in &chain.steps {
            let runs = (neo4rs && neo4rs_runs(step.name)) || (kuzu && kuzu_runs(step.name));
            if !runs {
                continue;
            }
            // `graph.run_on("movies", query)`: the database comes first.
            let position = usize::from(step.name.ends_with("_on"));
            let Some(query) = tree.arguments(step.call).get(position).map(|a| tree.strip(*a)) else {
                continue;
            };
            // `txn.run_queries(["...", "..."])`
            match tree.kind(query) {
                "array_expression" => given.extend(tree.children(query).map(|c| tree.strip(c))),
                _ => {
                    given.insert(query);
                }
            }
        }
    }
    let mut given: Vec<At> = given.into_iter().collect();
    given.sort_unstable();
    given
}

/// Whether a call makes a query of neo4rs: `query("...")`, `neo4rs::query(...)`,
/// `Query::new(...)`. A bare `query` is neo4rs's in a file that names the crate
/// and has no function of that name.
fn makes_query(file: &File, call: At) -> bool {
    let tree = file.tree;
    let Some(callee) = tree.called_path(call) else {
        return false;
    };
    let path = file.path(callee);
    match path.as_str() {
        "neo4rs::query" | "neo4rs::Query::new" => true,
        "query" => file.names.function_called(tree, "query", call).is_none(),
        _ => path.starts_with("neo4rs::") && last_segment(&path) == "query",
    }
}

/// What a text of Cypher says about the schema, as statements of the reader of
/// SQL: only a text that uses no label, so that a query that writes rows is no
/// description of a table. The lines are those of the text, from 0.
pub(super) fn statements(text: &str) -> Vec<ddl::Statement> {
    if !is_cypher(text) || !cypher_uses(text).is_empty() {
        return Vec::new();
    }
    let statement = |(op, line): (_, usize)| ddl::Statement {
        op,
        lines: (line as i64, line as i64),
        certain: true,
    };
    cypher_schema(text).into_iter().map(statement).collect()
}
