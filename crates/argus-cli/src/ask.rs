//! `argus ask`: a question about the code, answered from the graph by fixed
//! forms, without a model.
//!
//! The daemon keeps the graph of a folder it serves open and fresh, so it is
//! asked first. When none runs, or it does not serve the folder, the
//! repository's own graph is opened, as `argus impact` does.

use anyhow::{bail, Context, Result};
use argus_retrieve::ask::{ask, render_answer, Answer, AskOptions, EXAMPLES};
use argus_store::Store;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Bytes of an answer that are read: the tables of a large repository are some megabytes.
const ANSWER_LIMIT: u64 = 100 * 1024 * 1024;

#[derive(clap::Args)]
pub struct AskArgs {
    /// The question. Without one, the questions that can be asked are printed.
    question: Vec<String>,
    /// Print the answer as JSON.
    #[arg(long)]
    json: bool,
    /// The id of the thing that is meant, when a name fits several (listed with the answer).
    #[arg(long, value_name = "ID")]
    target: Option<String>,
    /// The address of the running daemon (`argus serve`).
    #[arg(long, env = "ARGUS_DAEMON", default_value = crate::report::DEFAULT_URL, hide = true)]
    daemon: String,
}

/// `argus ask`. `db` is the repository's own graph; `own` is true when it was
/// named on the command line, which leaves the daemon out.
pub fn run(args: &AskArgs, repo: &Path, db: &Path, own: bool) -> Result<()> {
    let question = args.question.join(" ");
    if question.trim().is_empty() {
        if args.json {
            println!("{}", json!({ "ok": true, "forms": EXAMPLES }));
        } else {
            println!("Questions that can be asked, with any name of this repository:");
            for q in EXAMPLES {
                println!("  {q}");
            }
            println!("A name may stand in quotes. It can be qualified (Cart.total), a path, or a path with a line.");
        }
        return Ok(());
    }
    let served = if own {
        None
    } else {
        let body = json!({ "repo": repo.to_string_lossy(), "question": question, "target": args.target });
        match from_daemon(&args.daemon, "ask", &body)? {
            Told::Answer(value) => serde_json::from_value(value).ok(),
            Told::NoSuchQuestion | Told::Nothing => None,
        }
    };
    let answer = match served {
        Some(answer) => answer,
        None => ask_graph(repo, db, &question, args.target.clone())?,
    };
    if args.json {
        let mut value = serde_json::to_value(&answer)?;
        if let Value::Object(map) = &mut value {
            map.insert("ok".to_string(), Value::Bool(true));
        }
        println!("{}", serde_json::to_string_pretty(&value)?);
    } else {
        print!("{}", render_answer(&answer));
    }
    Ok(())
}

/// What the daemon says to a question.
pub enum Told {
    Answer(Value),
    /// It is a daemon from before this question.
    NoSuchQuestion,
    /// No daemon of this version answers, or it has no graph of the folder: the
    /// repository's own graph may know.
    Nothing,
}

/// A client for the daemon. It is local: an HTTP_PROXY in the environment must
/// not catch it.
pub(crate) fn agent(limit: Duration) -> ureq::Agent {
    ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .proxy(None)
            .timeout_global(Some(limit))
            .build(),
    )
}

/// The status and the JSON of an answer of the daemon.
pub(crate) fn read(response: ureq::http::Response<ureq::Body>) -> Option<(u16, Value)> {
    let status = response.status().as_u16();
    let bytes = response
        .into_body()
        .with_config()
        .limit(ANSWER_LIMIT)
        .read_to_vec()
        .ok()?;
    Some((status, serde_json::from_slice(&bytes).ok()?))
}

/// Where the daemon at `url` has its API; `None` when none answers there.
/// Anything else may listen at the address: only a daemon that names itself is
/// sent something, and only at the address it gives for its API.
pub(crate) fn api_of(url: &str) -> Result<Option<String>> {
    let base = url.trim().trim_end_matches('/');
    if !base.starts_with("http://") {
        bail!("the daemon address must start with http:// (got `{base}`)");
    }
    let health = agent(Duration::from_secs(3))
        .get(format!("{base}/health"))
        .call()
        .ok()
        .and_then(read);
    Ok(match &health {
        Some((200, h)) if h["name"] == "argus" => h["api"]
            .as_str()
            .filter(|api| api.starts_with('/'))
            .map(|api| format!("{base}{}", api.trim_end_matches('/'))),
        _ => None,
    })
}

/// Sends `body` to the daemon's `endpoint`.
pub fn from_daemon(url: &str, endpoint: &str, body: &Value) -> Result<Told> {
    let Some(api) = api_of(url)? else {
        return Ok(Told::Nothing);
    };
    // As long as a graph tool may take: it waits for a folder that is being indexed.
    let sent = agent(Duration::from_secs(60))
        .post(format!("{api}/{endpoint}"))
        .header("content-type", "application/json")
        .send(body.to_string().as_bytes())
        .with_context(|| format!("the Argus daemon at {url} did not answer"))?;
    Ok(match read(sent) {
        // One without a graph of the folder says so.
        Some((200, value)) if value["why"] != argus_proxy::server::ASK_UNKNOWN_FOLDER => Told::Answer(value),
        Some((400 | 404, value)) if value["error"] == "no such endpoint" => Told::NoSuchQuestion,
        Some((404, _)) => Told::NoSuchQuestion,
        _ => Told::Nothing,
    })
}

/// The answer of the repository's own graph.
fn ask_graph(repo: &Path, db: &Path, question: &str, target: Option<String>) -> Result<Answer> {
    if !db.exists() {
        return Ok(argus_retrieve::ask::refused(format!(
            "{} has no code graph yet. Run `argus index` in it, or add the folder in Argus.",
            repo.display()
        )));
    }
    let store: Store = crate::open(db)?;
    let root: PathBuf = repo.to_path_buf();
    let fresh = argus_retrieve::is_current(&store, &root)?;
    ask(
        &store,
        question,
        &AskOptions {
            target,
            root: Some(root),
            fresh,
            ..AskOptions::default()
        },
    )
}
