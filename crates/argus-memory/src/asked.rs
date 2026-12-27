//! What `argus memory` asks of a project's memory, and the words it prints. The daemon answers
//! for a folder it serves, else the command itself: both say it as it is said here.

use crate::{export_pages, recall, refresh_pages, retain, search_pages, RecallOptions, RetainInput};
use anyhow::{bail, Result};
use argus_store::GraphStore;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// The daemon is sent it as `{"tool": "page", "arguments": {"slug": "decisions"}}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "tool", content = "arguments", rename_all = "lowercase")]
pub enum Asked {
    /// Store a fact.
    Retain(RetainInput),
    Recall {
        query: String,
        budget: usize,
    },
    /// Build the pages again, and write all of them out as files.
    Pages,
    Page {
        slug: String,
    },
}

/// What is printed.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Said {
    pub text: String,
    /// About the answer and no part of it, for stderr.
    pub note: String,
}

/// The answer of the memory in `store`, whose pages are mirrored to `pages_dir`. `now` is unix
/// seconds.
pub fn answer(store: &dyn GraphStore, pages_dir: Option<&Path>, asked: &Asked, now: i64) -> Result<Said> {
    let write_pages = || pages_dir.map(|dir| export_pages(store, dir)).transpose();
    let mut note = String::new();
    let text = match asked {
        Asked::Retain(fact) => {
            let kept = retain(store, fact, now)?;
            refresh_pages(store, now)?;
            write_pages()?;
            format!(
                "{:?}: {} (linked to {} code entities)\n",
                kept.outcome,
                kept.id,
                kept.links.len()
            )
        }
        Asked::Recall { query, budget } => {
            let opts = RecallOptions {
                budget: *budget,
                now,
                admit_recent_only: true,
                ..RecallOptions::default()
            };
            let found = recall(store, query, &opts, None)?;
            note = format!(
                "{} facts, {} tokens, {} left out\n",
                found.items.len(),
                found.tokens,
                found.omitted
            );
            let mut text = found.text;
            for hit in search_pages(store, query, 3)? {
                text += &format!("page {}: {}\n", hit.slug, hit.snippet.replace('\n', " "));
            }
            text
        }
        Asked::Pages => {
            let rebuilt = refresh_pages(store, now)?.len();
            let written = write_pages()?.unwrap_or_default();
            let place = pages_dir.map_or(String::new(), |dir| format!(" to {}", dir.display()));
            format!("{rebuilt} page(s) rebuilt, {written} file(s) written{place}\n")
        }
        Asked::Page { slug } => match store.get_page(slug)? {
            Some(page) => page.body,
            None => bail!("no page `{slug}`; `argus memory recall <words>` searches pages and facts"),
        },
    };
    Ok(Said { text, note })
}
