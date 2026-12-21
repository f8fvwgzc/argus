//! Index pipeline, traversal, ranking and evidence packs.

pub mod algo;
pub mod ask;
pub mod budget;
pub mod names;
pub mod near_tables;
pub mod ontology;
mod pack;
mod pipeline;
mod render;
mod report;
pub mod same;
pub mod schema;
mod seeds;
mod traverse;

pub use pack::{commit_line, evidence_pack, headline, EvidencePack, PackOptions, SHOWN_EARLIER};
pub use pipeline::{
    finished_run, index_repo, index_repo_fresh, index_repo_with, is_current, refresh_if_stale, refresh_if_stale_with,
    resolve_edges, start_from_copy, unix_now, Freshness, IndexOptions, IndexReport,
};
pub use render::{render_deps, render_impact, render_impact_chain, render_trace, render_trace_chain};
pub use report::{
    architecture, compute_metrics, overview, refresh_graph_views, repo_map, Community, ARCHITECTURE_SLUG,
    GRAPH_PAGE_KIND, OVERVIEW_SLUG,
};
pub use seeds::{find_seeds, name_candidates, Seed, SeedOptions};
pub use traverse::{
    dependencies, dependencies_of, dependents_of, impact, resolve_targets, trace, CallPlace, Deps, Impact, Reached,
    Trace, Walk, WalkOptions,
};
