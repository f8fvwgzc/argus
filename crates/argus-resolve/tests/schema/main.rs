//! Behaviour of `argus_resolve::schema` on hand-written sites: which files make
//! one database, in which order they run, what each statement changes, and how
//! classes meet tables.
//!
//! Every test goes through `support::Files::schema`, which also checks that the
//! result does not depend on the order of the files and sites, and what must
//! hold for every schema.

mod beside;
mod chains;
mod class_steps;
mod classes;
mod completed;
mod django;
mod graph;
mod random;
mod replay;
mod support;
