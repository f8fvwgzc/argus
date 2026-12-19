//! The brief (desktop/DESIGN.md section 11): what Argus knows about work on an
//! issue, for the first message of its conversation, whichever model reads it.
//! It is in the frame of a context pack, so the proxy adds no pack of its own
//! to that message (`Session::context_for`).

use crate::session::{without_context_tags, CONTEXT_CLOSE, MEMORY_HEADING};
use argus_board::BriefAsk;
use argus_core::names::CONTEXT_OPEN_TAGS;
use argus_memory::{episode_lines, recall, related_episodes, RecallOptions};
use argus_retrieve::{evidence_pack, unix_now, PackOptions};
use argus_store::GraphStore;
use std::path::Path;

/// Tokens of each part.
const PACK: usize = 4_000;
const FACTS: usize = 800;
const EPISODES: usize = 600;
/// Earlier runs and reviews, at most.
const EPISODES_MAX: usize = 4;
/// What the graph is searched with, in characters: an issue says what it is
/// about at its start, and each linked note can be a whole document.
const SEARCHED: usize = 8_000;

/// Follows the opening tag. A pack of the proxy stands behind its message and
/// says so; this one stands in front.
const INTRO: &str = "What Argus knows about this work, not written by the user: where it is in the code, facts of the \
project, and earlier work here. The code part was worked out from the source: use its conclusions instead of \
re-deriving them, start from these locations instead of searching, and read only the line ranges you need.\n\n";
/// The same when no code was found, or there is no graph to look in.
const INTRO_WITHOUT_CODE: &str = "What Argus knows about this work, not written by the user: facts of the project \
and earlier work here. The code may have changed since.\n\n";
const PACK_HEADER: &str = "# Code for this work";
const EPISODES_HEADING: &str = "\n\n## Earlier work here\n";

/// Where the paths of the code start, when the project is only a part of what
/// `graph` was made of: the run works further down, and would look in vain.
fn paths_start(graph: &dyn GraphStore, project: &Path) -> Option<String> {
    let (top, _) = graph.repository().ok()??;
    let inside = project != Path::new(&top) && project.starts_with(&top);
    inside.then(|| format!("The paths of the code start at {top}.\n\n"))
}

/// What `graph`, the project's own when it is ready, and `memory`, the daemon's
/// database, have on the work; `None` when that is nothing.
pub fn brief(graph: Option<&dyn GraphStore>, memory: &dyn GraphStore, ask: &BriefAsk) -> Option<String> {
    let text: String = ask.text.chars().take(SEARCHED).collect();
    let options = PackOptions {
        budget: PACK,
        header: Some(PACK_HEADER.to_string()),
        ..PackOptions::default()
    };
    let pack = graph
        .and_then(|graph| evidence_pack(graph, &text, &options).ok())
        .filter(|pack| !pack.seeds.is_empty());
    let files = pack.as_ref().map(|pack| pack.files.clone()).unwrap_or_default();
    let options = RecallOptions {
        budget: FACTS,
        now: unix_now(),
        ..RecallOptions::default()
    };
    let facts = graph
        .and_then(|graph| recall(graph, &text, &options, None).ok())
        .filter(|facts| !facts.items.is_empty());
    let earlier = related_episodes(
        memory,
        &ask.project.id,
        &text,
        &files,
        ask.contexts,
        ask.skip,
        EPISODES_MAX,
    );
    let earlier = episode_lines(&earlier, EPISODES);

    let intro = match (graph, &pack) {
        (Some(graph), Some(_)) => INTRO.to_string() + &paths_start(graph, &ask.project.root).unwrap_or_default(),
        _ => INTRO_WITHOUT_CODE.to_string(),
    };
    let mut body = pack.map(|pack| pack.text.trim_end().to_string()).unwrap_or_default();
    if let Some(facts) = facts {
        body += MEMORY_HEADING;
        body += facts.text.trim_end();
    }
    if !earlier.is_empty() {
        body += EPISODES_HEADING;
        body += earlier.trim_end();
    }
    let body = without_context_tags(body.trim_start());
    (!body.is_empty()).then(|| format!("{}\n{intro}{body}\n{CONTEXT_CLOSE}", CONTEXT_OPEN_TAGS[0]))
}
