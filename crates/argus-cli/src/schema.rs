//! `argus schema`: the tables the files of a repository describe, all of them
//! or one, read from the graph without a model.
//!
//! The way to the graph is that of `argus ask`: the daemon when it serves the
//! folder, else the repository's own graph.

use crate::ask::{from_daemon, Told};
use crate::control::daemon::address;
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
    /// The address of the running daemon (`argus serve`). Default: where `argus daemon` looks for it.
    #[arg(long, env = "ARGUS_DAEMON", hide = true)]
    daemon: Option<String>,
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
    Ok(render_found(&found, &known))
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
    let mut told = Told::Nothing;
    if !own {
        let daemon = address(args.daemon.as_deref());
        told = from_daemon(&daemon, "schema", &json!({ "repo": repo.to_string_lossy() }))?;
        if let Told::Answer(value) = told {
            if let Some(reason) = value["reason"].as_str() {
                bail!("{reason}");
            }
            return Ok(serde_json::from_value(value)?);
        }
    }
    let nothing = || crate::ask::no_graph(repo, &told);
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
