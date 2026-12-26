//! Import resolution, call graph, API, database-table and queue edges. Pure: no database access.
//!
//! [`resolve`] takes what the indexer extracted from every file of a repository
//! (symbols, call sites, import sites and fact sites) and returns the derived
//! nodes and edges. Each edge says how it was found:
//!
//! * `static`: the source itself names the target, through the enclosing class,
//!   the same file, an import, or a string literal;
//! * `inferred`: exactly one symbol in the repository has the right name;
//! * `unresolved`: several do. The edge then points at a placeholder node and has
//!   confidence 0. A candidate is never picked.
//!
//! [`schema()`] takes what the files say about databases and returns the tables
//! they leave, from all migrations, snapshots and model classes together.
//!
//! These functions read nothing but their arguments and their output is sorted,
//! so the same input gives the same output whatever order its vectors are in and
//! however many threads work on it.

mod calls;
mod clients;
mod crates;
mod crew;
mod derive;
mod dropped;
mod edges;
mod facts;
mod folders;
mod go;
mod go_modules;
mod implied;
mod imports;
mod kept;
mod known_names;
mod lookup;
mod model_classes;
mod mounts;
mod near;
mod python_fixtures;
mod python_modules;
mod python_names;
mod python_tasks;
mod python_views;
mod reach;
mod receiver;
mod requests;
mod routes;
mod rust_modules;
mod schema;
mod script_modules;
mod shapes;
mod shared;
mod symbols;
mod tables;
mod targets;
mod typed;
mod types;
mod written;

pub use dropped::{dropped_name, Dropped};
pub use known_names::NuxtNames;
pub use python_modules::is_of_python;
pub use reach::is_of_javascript;
pub use schema::{no_tables, schema};

use argus_core::{CallSite, ResolveInput, Resolved};
use std::convert::Infallible;

/// Counts the changes of the rules that make edges. Raise it with every one:
/// edges are only made again when a file changed, so a graph stored by an older
/// Argus keeps its old edges until somebody sees that this number is another.
pub const RULES: u32 = 25;

/// Resolve a whole repository. Nodes are sorted by label and id, edges by type,
/// `from` and `to`, with at most one edge per (from, to, type).
pub fn resolve(input: &ResolveInput) -> Resolved {
    let each_call = |take: &mut dyn FnMut(CallSite)| {
        input.calls.iter().cloned().for_each(take);
        Ok::<(), Infallible>(())
    };
    match resolve_with(input, 1, each_call) {
        Ok(resolved) => resolved,
        Err(never) => match never {},
    }
}

/// As [`resolve`], with the calls from `each_call`, which hands them over one after
/// another, and none in `input`. They are most of what is known of a repository, and
/// each of them is needed only once. Many of them are resolved on `threads` threads.
pub fn resolve_with<E>(
    input: &ResolveInput,
    threads: usize,
    each_call: impl FnOnce(&mut dyn FnMut(CallSite)) -> Result<(), E>,
) -> Result<Resolved, E> {
    let ix = symbols::Index::new(input);
    let mut out = edges::Output::default();
    let imports = imports::Imports::resolve(&ix, input, &mut out);
    // Class id -> the base names it extends, as written. Lets `self.method()`
    // reach a method defined on a base class.
    let mut bases: std::collections::HashMap<&str, Vec<(&str, i64)>> = std::collections::HashMap::new();
    for f in input.facts.iter().filter(|f| f.kind == argus_core::fact::INHERITS) {
        bases
            .entry(f.symbol_id.as_str())
            .or_default()
            .push((f.key.as_str(), f.line));
    }
    let meanings = lookup::Meanings::new(&input.facts);
    let packages = go::Packages::new(&ix, input);
    let types = types::Types::new(&ix, &imports, &packages, input);
    let tasks = python_tasks::Tasks::new(&input.facts);
    let fixtures = python_fixtures::Fixtures::new(&ix, &input.facts);
    let kept = kept::Kept::new(&input.facts);
    let resolver = lookup::Resolver {
        ix: &ix,
        imports: &imports,
        bases: &bases,
        meanings: &meanings,
        types: &types,
        packages: &packages,
        tasks: &tasks,
        fixtures: &fixtures,
        kept: &kept,
    };
    let stated = typed::Stated::new(&input.facts);
    let (mut out, remembered) = crew::resolve(&resolver, &stated, threads, each_call, out)?;
    // Before the edges to tables: they end at the tables that are described.
    let working = shared::working_files(input);
    let shared = shared::database_folders(input, &working);
    let sites = schema::completed(&input.files, &input.symbols, &input.schema, &shared);
    let known = schema::Known {
        files: &input.files,
        sites: &sites,
        making_tables: &remembered.making_tables,
        shared: &shared,
        working: &working,
    };
    let apart = schema::Apart::new(&known, out.edges());
    let schema = schema::schema_of(&input.files, &sites, &shared, &apart);
    let tables = tables::Tables::new(&ix, &schema, &shared, &apart, out.edges());
    tables.add_nodes(&schema, &mut out);
    tables.add_keys(&schema, &mut out);
    tables.add_views(&ix, &sites, &mut out);
    let typed = typed::Typed::new(&resolver, &stated);
    let models = facts::resolve(&typed, &tables, input, &sites, &remembered.names, &mut out);
    derive::derive(&ix, &tables, &models, &mut out);
    let mut resolved = out.finish();
    resolved.schema = schema;
    Ok(resolved)
}
