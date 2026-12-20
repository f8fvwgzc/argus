//! `argus schema`: the tables the files of a repository describe, all of them
//! or one, read from the graph without a model.
//!
//! The way to the graph is that of `argus ask`: the daemon when it serves the
//! folder, else the repository's own graph.

use crate::ask::{from_daemon, Told};
use anyhow::{anyhow, bail, Result};
use argus_retrieve::schema::{known, render_found, render_tables, Known};
use argus_store::{GraphStore, Store};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

#[derive(clap::Args)]
pub struct SchemaArgs {
    /// The table to tell everything about. Without one, all tables are listed.
    table: Option<String>,
    /// Ask as from this folder. Default: the current one.
    #[arg(long, value_name = "DIR", conflicts_with = "repo")]
    pub path: Option<PathBuf>,
    /// Only this database: its folder, the end of it, or its id. Default: all.
    #[arg(long, value_name = "NAME")]
    database: Option<String>,
    /// Print the answer as JSON.
    #[arg(long)]
    json: bool,
    /// The address of the running daemon (`argus serve`).
    #[arg(long, env = "ARGUS_DAEMON", default_value = crate::report::DEFAULT_URL, hide = true)]
    daemon: String,
}

/// `argus schema`. `db` is the repository's own graph; `own` is true when it
/// was named on the command line, which leaves the daemon out.
pub fn run(args: &SchemaArgs, repo: &Path, db: &Path, own: bool) -> Result<()> {
    let answer = read(args, repo, db, own).and_then(|known| answer(args, known));
    match answer {
        Ok(text) => {
            print!("{text}");
            Ok(())
        }
        Err(e) if args.json => {
            println!("{}", json!({ "ok": false, "reason": format!("{e:#}") }));
            // The reason is printed; only the exit code is left to tell.
            std::process::exit(1);
        }
        Err(e) => Err(e),
    }
}

fn answer(args: &SchemaArgs, mut known: Known) -> Result<String> {
    if let Some(name) = &args.database {
        known = known.only(name).map_err(|e| anyhow!(e))?;
    }
    let Some(name) = &args.table else {
        if !args.json {
            return Ok(render_tables(&known));
        }
        let databases: Vec<_> = known.databases().collect();
        let uses: Vec<_> = known.uses_of_asked().collect();
        return pretty(
            &json!({ "ok": true, "fresh": known.fresh, "databases": databases, "uses": uses, "no_tables": known.no_tables }),
        );
    };
    let found = known.find(name);
    if found.is_empty() {
        bail!("{}", unknown(name, args.database.as_deref(), &known.closest(name)));
    }
    if args.json {
        return pretty(&json!({ "ok": true, "fresh": known.fresh, "tables": found }));
    }
    Ok(render_found(&found, known.fresh))
}

fn pretty(value: &Value) -> Result<String> {
    Ok(serde_json::to_string_pretty(value)? + "\n")
}

fn unknown(name: &str, database: Option<&str>, closest: &[&str]) -> String {
    let within = database.map(|d| format!(" in the database `{d}`")).unwrap_or_default();
    let close = match closest {
        [] => "No table is known there at all.".to_string(),
        names => format!("The closest names: {}.", names.join(", ")),
    };
    format!("No table `{name}` was found{within}. {close}")
}

/// What is known, from the daemon when it has the folder, else from the
/// repository's own graph.
fn read(args: &SchemaArgs, repo: &Path, db: &Path, own: bool) -> Result<Known> {
    let mut is_old = false;
    if !own {
        match from_daemon(&args.daemon, "schema", &json!({ "repo": repo.to_string_lossy() }))? {
            Told::Answer(value) => {
                if let Some(reason) = value["reason"].as_str() {
                    bail!("{reason}");
                }
                return Ok(serde_json::from_value(value)?);
            }
            Told::NoSuchQuestion => is_old = true,
            Told::Nothing => {}
        }
    }
    let nothing = || {
        let repo = repo.display();
        if is_old {
            anyhow!(
                "{repo} has no code graph of its own, and the Argus that is running is older than this command. \
                 Update Argus, or run `argus index` in the folder."
            )
        } else {
            anyhow!("{repo} has no code graph yet. Run `argus index` in it, or add the folder in Argus.")
        }
    };
    if !db.exists() {
        return Err(nothing());
    }
    let store: Store = crate::open(db)?;
    if store.is_emptied()? {
        bail!("{}: {}", repo.display(), argus_retrieve::ask::EMPTIED);
    }
    if store.last_run()?.is_none() {
        return Err(nothing());
    }
    let fresh = argus_retrieve::is_current(&store, repo)?;
    known(&store, fresh)
}
