//! Index pipeline, traversal, ranking and evidence packs.

pub mod algo;
pub mod already;
pub mod ask;
pub mod budget;
mod close;
mod components;
pub mod definitions;
mod far_tests;
mod file_now;
mod later;
mod may_run;
pub mod members;
pub mod names;
pub mod near_tables;
pub mod ontology;
mod pack;
mod pipeline;
mod render;
mod report;
pub mod resources;
pub mod roles;
pub mod said;
pub mod same;
pub mod schema;
mod second_names;
mod sections;
mod seeds;
mod table_users;
mod traverse;
mod users;
mod whole_type;

pub use argus_index::{is_document, lang_of, withhold, ABOUT_NOT_SHOWN, NOT_SHOWN};
pub use close::close_to;
pub use components::components_by_tag;
pub use file_now::FileNow;
pub use later::Later;
pub use may_run::{is_constructor, Fork, ThroughBases};
pub use pack::{already_pack, commit_line, evidence_pack, headline, EvidencePack, PackOptions, SHOWN_EARLIER};
pub use pipeline::{
    finished_run, index_repo, index_repo_fresh, index_repo_with, is_current, is_of_another_version, refresh_if_stale,
    refresh_if_stale_with, resolve_edges, start_from_copy, unix_now, Freshness, IndexOptions, IndexReport,
};
pub use render::{
    render_deps, render_impact, render_impact_chain, render_trace, render_trace_chain, see_all, see_more_by,
};
pub use report::{
    architecture, architecture_within, compute_metrics, overview, refresh_graph_views, repo_map, Community,
    ARCHITECTURE_SLUG, GRAPH_PAGE_KIND, OVERVIEW_SLUG,
};
pub use second_names::{called_otherwise, second_name};
pub use seeds::{find_seeds, name_candidates, starting_points, Alike, Seed, SeedOptions, StartingPoints};
pub use traverse::{
    as_one_file, dependencies, dependencies_of, dependents_of, impact, resolve_targets, trace, Beyond, CallPlace, Deps,
    Impact, Reached, Trace, Walk, WalkOptions,
};
pub use users::{can_be_used, is_property, users, Users};
pub use whole_type::also_written_in;
