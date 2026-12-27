//! `argus same`: functions that repeat another function of the repository,
//! found by comparing their words, without a model.
//!
//! The way to the functions is that of `argus ask`: the daemon when it serves
//! the folder, else the repository's own graph.

use crate::ask::{from_daemon, Told};
use crate::control::daemon::address;
use anyhow::{anyhow, bail, Context, Result};
use argus_retrieve::same::{render, report, Asked, Report};
use argus_store::{GraphStore, Store};
use serde_json::json;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long a person waits at most. All functions are read for the first answer.
const WAIT: Duration = Duration::from_secs(120);

#[derive(clap::Args)]
pub struct SameArgs {
    /// A file or a folder whose functions are compared. Without one, those of the
    /// files that differ from the last commit.
    pub path: Option<PathBuf>,
    /// Compare all functions of the repository with each other.
    #[arg(long, conflicts_with = "path")]
    all: bool,
    /// Print the answer as JSON.
    #[arg(long)]
    json: bool,
    /// The address of the running daemon (`argus serve`). Default: where `argus daemon` looks for it.
    #[arg(long, env = "ARGUS_DAEMON", hide = true)]
    daemon: Option<String>,
}

/// `argus same`. `db` is the repository's own graph; `own` is true when it was
/// named on the command line, which leaves the daemon out.
pub fn run(args: &SameArgs, repo: &Path, db: &Path, own: bool) -> Result<()> {
    let answer = asked(args, repo).and_then(|asked| Ok((read(args, repo, db, own, &asked)?, asked)));
    match answer {
        Ok((report, asked)) if args.json => {
            let mut value = serde_json::to_value(&report)?;
            value["ok"] = json!(true);
            value["asked"] = json!(asked);
            println!("{}", serde_json::to_string_pretty(&value)?);
            Ok(())
        }
        Ok((report, asked)) => {
            print!("{}", render(&report, &asked));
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

/// The folder `path` is, or is in.
pub fn folder_of(path: &Path) -> Result<PathBuf> {
    let full = path
        .canonicalize()
        .with_context(|| format!("cannot open {}", path.display()))?;
    let folder = full.parent().filter(|_| full.is_file()).map(Path::to_path_buf);
    Ok(folder.unwrap_or(full))
}

fn asked(args: &SameArgs, repo: &Path) -> Result<Asked> {
    let Some(path) = &args.path else {
        return Ok(if args.all { Asked::All } else { Asked::Changed });
    };
    let full = path
        .canonicalize()
        .with_context(|| format!("cannot open {}", path.display()))?;
    let inside = full
        .strip_prefix(repo)
        .map_err(|_| anyhow!("{} is not in the repository {}", path.display(), repo.display()))?;
    let parts: Vec<_> = inside.iter().map(|p| p.to_string_lossy()).collect();
    Ok(Asked::Under(parts.join("/")))
}

/// The report of the daemon when it has the folder, else from the repository's
/// own graph.
fn read(args: &SameArgs, repo: &Path, db: &Path, own: bool, asked: &Asked) -> Result<Report> {
    let until = Instant::now() + WAIT;
    let mut told = Told::Nothing;
    if !own {
        let daemon = address(args.daemon.as_deref());
        loop {
            let body = json!({ "repo": repo.to_string_lossy(), "asked": asked });
            match from_daemon(&daemon, "same", &body)? {
                // All functions are read for the first time: it will be done soon.
                Told::Answer(value) if value["why"] == "reading" && Instant::now() < until => {
                    std::thread::sleep(Duration::from_millis(200));
                }
                Told::Answer(value) => {
                    if let Some(reason) = value["reason"].as_str() {
                        bail!("{reason}");
                    }
                    return Ok(serde_json::from_value(value)?);
                }
                other => {
                    told = other;
                    break;
                }
            }
        }
    }
    let nothing = || crate::ask::no_graph(repo, &told);
    if !db.exists() {
        return Err(nothing());
    }
    let store: Store = crate::open(db)?;
    // A graph an older version made is emptied when it is opened.
    if store.last_run()?.is_none() {
        return Err(nothing());
    }
    report(&store, repo, asked, until)?
        .ok_or_else(|| anyhow!("the functions could not be compared within {} seconds", WAIT.as_secs()))
}
