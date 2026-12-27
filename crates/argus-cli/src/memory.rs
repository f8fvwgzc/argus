//! `argus memory`: the facts and pages of a project.
//!
//! There are two memories. The daemon keeps one for each folder it serves, and Codex gets its
//! facts from that one: so the daemon is asked first, as for `argus ask`. The other one is beside
//! the repository's own graph. Which one it was is said on stderr.

use crate::ask::{from_daemon, Told};
use crate::control::daemon::address;
use anyhow::{bail, Context, Result};
use argus_memory::{answer, Asked, RetainInput, Said};
use argus_retrieve::unix_now;
use serde_json::json;
use std::path::Path;

/// Said of a fact that neither of the two has.
const NOT_STORED: &str = "the fact is not stored.";
const KEPT_BY_DAEMON: &str = "kept by the Argus that is running. Codex can find it, in every worktree of this \
                              repository that Argus has a graph of.";

#[derive(clap::Args)]
pub struct MemoryArgs {
    #[command(subcommand)]
    cmd: MemoryCmd,
    /// The address of the running daemon (`argus serve`). Default: where `argus daemon` looks for it.
    #[arg(long, env = "ARGUS_DAEMON", hide = true, global = true)]
    daemon: Option<String>,
}

#[derive(clap::Subcommand)]
enum MemoryCmd {
    /// Store one fact.
    Retain {
        text: String,
        /// world, experience, decision, convention or observation.
        #[arg(long, default_value = "world")]
        kind: String,
        /// What it is about; a newer fact with the same key replaces it.
        #[arg(long, default_value = "")]
        key: String,
        #[arg(long = "tag")]
        tags: Vec<String>,
    },
    /// Facts that match a query, packed to a token budget.
    Recall {
        query: String,
        #[arg(long, default_value_t = 800)]
        budget: usize,
    },
    /// Rebuild the memory pages and write all pages out as files.
    Pages,
    /// Print one page.
    Page { slug: String },
}

impl MemoryCmd {
    fn asked(&self) -> Asked {
        match self {
            MemoryCmd::Retain { text, kind, key, tags } => Asked::Retain(RetainInput {
                text: text.clone(),
                kind: kind.clone(),
                key: key.clone(),
                tags: tags.clone(),
                source: "cli".to_string(),
                valid_at: None,
            }),
            MemoryCmd::Recall { query, budget } => Asked::Recall {
                query: query.clone(),
                budget: *budget,
            },
            MemoryCmd::Pages => Asked::Pages,
            MemoryCmd::Page { slug } => Asked::Page { slug: slug.clone() },
        }
    }
}

/// The memory beside the repository's own graph.
pub struct Own<'a> {
    pub repo: &'a Path,
    pub db: &'a Path,
    pub pages_dir: &'a Path,
    /// The graph was named on the command line, which leaves the daemon out.
    pub is_named: bool,
}

impl Own<'_> {
    /// The address of the daemon that is asked first.
    fn daemon(&self, given: Option<&str>) -> Option<String> {
        (!self.is_named).then(|| address(given))
    }
}

/// `argus memory`.
pub fn run(args: &MemoryArgs, own: &Own) -> Result<()> {
    let daemon = own.daemon(args.daemon.as_deref());
    let (said, place) = ask(&args.cmd.asked(), daemon.as_deref(), own)?;
    print!("{}", said.text);
    eprint!("{}", said.note);
    if let Some(place) = place {
        eprintln!("argus: {place}");
    }
    Ok(())
}

/// Stores facts as `argus memory retain` does.
pub struct Keeper<'a> {
    /// The daemon's address, when one was given.
    pub daemon: Option<&'a str>,
    pub own: &'a Own<'a>,
}

impl Keeper<'_> {
    /// Store `facts`, and say on stderr what became of them.
    pub fn keep(&self, facts: Vec<RetainInput>) -> Result<()> {
        let daemon = self.own.daemon(self.daemon);
        let mut places: Vec<String> = Vec::new();
        let mut failed = Ok(());
        let mut facts = facts.into_iter();
        while let Some(fact) = facts.next() {
            let key = fact.key.clone();
            match ask(&Asked::Retain(fact), daemon.as_deref(), self.own) {
                Ok((said, place)) => {
                    eprintln!("retained {key}: {}", said.text.split(':').next().unwrap_or_default());
                    places.extend(place.filter(|place| !places.contains(place)));
                }
                Err(why) => {
                    let more = match facts.len() {
                        0 => String::new(),
                        n => format!("; {n} more not tried"),
                    };
                    failed = Err(why.context(format!("stopped at {key}{more}")));
                    break;
                }
            }
        }
        for place in places {
            eprintln!("argus: {place}");
        }
        failed
    }
}

/// The answer of the daemon's memory, else of the own one; and of a fact where it is now, as a
/// sentence.
fn ask(asked: &Asked, daemon: Option<&str>, own: &Own) -> Result<(Said, Option<String>)> {
    let Some(daemon) = daemon else {
        return ask_own_graph(asked, own, None);
    };
    let is_fact = matches!(asked, Asked::Retain(_));
    let mut body = json!(asked);
    body["repo"] = json!(own.repo.to_string_lossy());
    let why = match from_daemon(daemon, "memory", &body)? {
        Told::Answer(value) => {
            if let Some(reason) = value["reason"].as_str() {
                // What is wrong with a fact says by itself that it is not stored.
                if is_fact && value["why"] != "refused" {
                    bail!("{NOT_STORED} {reason}");
                }
                bail!("{reason}");
            }
            return Ok((
                serde_json::from_value(value)?,
                is_fact.then(|| KEPT_BY_DAEMON.to_string()),
            ));
        }
        Told::NoAnswer(why) => why,
        Told::NoSuchQuestion => "it is older than this command. Update Argus.".to_string(),
        Told::Nothing => "it has no graph of this folder. Add the folder there.".to_string(),
    };
    ask_own_graph(asked, own, Some(&why))
}

/// [`ask`] of the own memory alone. `why_not`: why it is not the daemon's, when that one was asked
/// first.
fn ask_own_graph(asked: &Asked, own: &Own, why_not: Option<&str>) -> Result<(Said, Option<String>)> {
    let is_fact = matches!(asked, Asked::Retain(_));
    let (did_not, again) = match is_fact {
        true => ("get it", " Store it again to give it to Codex."),
        false => ("answer", ""),
    };
    let not_there = why_not.map(|why| format!(" The Argus that Codex goes through did not {did_not}: {why}{again}"));
    let not_there = not_there.unwrap_or_default();
    let db = own.db.display();
    // Only a fact makes one.
    if !is_fact && !own.db.exists() {
        bail!("there is no graph at {db}.{not_there}");
    }
    // Before the answer, as it can also be why there is none.
    if !is_fact && why_not.is_some() {
        eprintln!("argus: this is the memory in {db}.{not_there}");
    }
    let mut store = crate::open(own.db);
    if is_fact {
        store = store.with_context(|| format!("{NOT_STORED}{not_there}"));
    }
    let said = answer(&store?, Some(own.pages_dir), asked, unix_now())?;
    let readers = match why_not {
        Some(_) => ", which only commands in a terminal and `argus mcp` read",
        None => "",
    };
    Ok((said, is_fact.then(|| format!("kept in {db}{readers}.{not_there}"))))
}
