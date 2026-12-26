//! Behaviour of `argus_resolve::resolve` on hand-built inputs: one or more tests
//! per rule and per provenance outcome, for Python, for TypeScript/JavaScript, and
//! for the languages the indexer reads through a grammar and a tags query.
//!
//! Every test resolves through `support::run`, which also checks the invariants
//! (confidence bands, justified static edges, sorted output, same output for
//! shuffled input) on that test's input.

mod apart;
mod as_types;
mod clients;
mod constants;
mod derived;
mod facts;
mod folders;
mod go;
mod guesses;
mod handed_on;
mod invariants;
mod mounts;
mod other;
mod python;
mod python_tasks;
mod python_values;
mod python_views;
mod random;
mod requests;
mod review;
mod rust_modules;
mod scenarios;
mod script;
mod script_modules;
mod support;
mod tables;
mod targets;
mod typed;
