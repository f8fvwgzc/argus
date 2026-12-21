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
//! Both functions read nothing but their arguments and their output is sorted,
//! so the same input gives the same output whatever order its vectors are in.

mod calls;
mod crates;
mod derive;
mod dropped;
mod edges;
mod facts;
mod folders;
mod go;
mod go_modules;
mod implied;
mod imports;
mod lookup;
mod model_classes;
mod mounts;
mod near;
mod python_modules;
mod reach;
mod receiver;
mod routes;
mod schema;
mod shared;
mod symbols;
mod tables;
mod targets;
mod typed;
mod types;
mod written;

pub use dropped::{dropped_name, Dropped};
pub use python_modules::is_of_python;
pub use schema::{no_tables, schema};

use argus_core::{ResolveInput, Resolved};

/// Counts the changes of the rules that make edges. Raise it with every one:
/// edges are only made again when a file changed, so a graph stored by an older
/// Argus keeps its old edges until somebody sees that this number is another.
pub const RULES: u32 = 24;

/// Resolve a whole repository. Nodes are sorted by label and id, edges by type,
/// `from` and `to`, with at most one edge per (from, to, type).
pub fn resolve(input: &ResolveInput) -> Resolved {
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
    let resolver = lookup::Resolver {
        ix: &ix,
        imports: &imports,
        bases: &bases,
        meanings: &meanings,
        types: &types,
        packages: &packages,
    };
    let typed = typed::Typed::new(&resolver, &input.facts);
    calls::resolve(&typed, &input.calls, &mut out);
    // Before the edges to tables: they end at the tables that are described.
    let working = shared::working_files(input);
    let shared = shared::database_folders(input, &working);
    let sites = schema::completed(&input.files, &input.symbols, &input.schema, &shared);
    let known = schema::Known {
        files: &input.files,
        sites: &sites,
        calls: &input.calls,
        shared: &shared,
        working: &working,
    };
    let apart = schema::Apart::new(&known, out.edges());
    let schema = schema::schema_of(&input.files, &sites, &shared, &apart);
    let tables = tables::Tables::new(&ix, &schema, &shared, &apart);
    tables.add_nodes(&schema, &mut out);
    tables.add_keys(&schema, &mut out);
    tables.add_views(&ix, &sites, &mut out);
    let models = facts::resolve(&resolver, &tables, input, &sites, &mut out);
    derive::derive(&ix, &tables, &models, &mut out);
    let mut resolved = out.finish();
    resolved.schema = schema;
    resolved
}
