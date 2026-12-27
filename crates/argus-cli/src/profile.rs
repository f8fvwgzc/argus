//! `argus profile`: give the daemon a recorded profile, see what it keeps, and
//! read what Codex would be told.
//!
//! The daemon does the work: it owns the database and the graph the functions
//! are tied to. The command sends the place of the file, never its content.

use crate::ask::{agent, api_of, read};
use crate::control::daemon::address;
use crate::report::local_time;
use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(clap::Args)]
pub struct ProfileArgs {
    #[command(subcommand)]
    cmd: ProfileCmd,
    /// The address of the running daemon (`argus serve`). Default: where `argus daemon` looks for it.
    #[arg(long, env = "ARGUS_DAEMON", hide = true, global = true)]
    daemon: Option<String>,
}

#[derive(clap::Subcommand)]
enum ProfileCmd {
    /// Read a recorded profile and keep it for its folder.
    ///
    /// Record it with the profiler of the language, then import the file:
    ///
    ///   Node:    node --cpu-prof app.js                       (*.cpuprofile)
    ///   Go:      go test -cpuprofile cpu.out -bench .         (pprof)
    ///   Rust:    samply record --save-only --unstable-presymbolicate -o run.json.gz target/release/app
    ///   Python:  py-spy record --format speedscope -o run.speedscope.json -- python app.py
    ///
    /// Collapsed stacks (`a;b;c 12`, also from `py-spy --format raw`), speedscope
    /// files and profiles of the Firefox Profiler are read as well.
    #[command(verbatim_doc_comment)]
    Import {
        file: PathBuf,
        /// What was measured, in your words. Codex reads it. Default: the name of the file.
        #[arg(long)]
        title: Option<String>,
        /// The folder of the code. Default: the git repository of the current directory.
        #[arg(long, value_name = "DIR")]
        path: Option<PathBuf>,
    },
    /// The profiles of the folder, the newest recording first.
    List {
        /// The folder of the code. Default: the git repository of the current directory.
        #[arg(long, value_name = "DIR")]
        path: Option<PathBuf>,
        /// Print the answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// The text Codex would get from a profile, or why it would get none.
    ///
    /// Without an ID, what it would get now for a message about speed.
    Show {
        /// The id `argus profile list` shows, or the start of it.
        id: Option<String>,
        /// The folder of the code. Default: the git repository of the current directory.
        #[arg(long, value_name = "DIR")]
        path: Option<PathBuf>,
        /// Print the answer as JSON.
        #[arg(long)]
        json: bool,
    },
    /// Delete a profile.
    Delete {
        /// The id `argus profile list` shows, or the start of it.
        id: String,
    },
}

/// `argus profile`. `repo` is the repository of the current directory, or the
/// one named with `--repo`.
pub fn run(args: &ProfileArgs, repo: &Path) -> Result<()> {
    let api = match api_of(&address(args.daemon.as_deref()))? {
        Ok(api) => api,
        Err(why) => bail!("{why}"),
    };
    let daemon = Profiles { api };
    let folder = |path: &Option<PathBuf>| -> Result<String> {
        let path = path.as_deref().unwrap_or(repo);
        let path = path
            .canonicalize()
            .with_context(|| format!("cannot open {}", path.display()))?;
        Ok(path.to_string_lossy().into_owned())
    };
    match &args.cmd {
        ProfileCmd::Import { file, title, path } => {
            let file = file
                .canonicalize()
                .with_context(|| format!("cannot open {}", file.display()))?;
            let body = json!({ "path": file.to_string_lossy(), "repo": folder(path)?, "title": title });
            print!("{}", imported(&daemon.call("POST", "/import", Some(&body))?));
        }
        ProfileCmd::List { path, json } => {
            let folder = folder(path)?;
            let found = daemon.call("GET", &format!("?repo={}", encoded(&folder)), None)?;
            match json {
                true => println!("{}", serde_json::to_string_pretty(&found)?),
                false => print!("{}", listed(&found, &folder)),
            }
        }
        ProfileCmd::Show { id, path, json } => {
            let id = id.as_deref().map(|id| daemon.whole_id(id)).transpose()?;
            let at = id.map_or(String::new(), |id| format!("/{id}"));
            // A named profile is of its own project, whichever folder this is.
            let shown = daemon.call("GET", &format!("{at}/hot?repo={}", encoded(&folder(path)?)), None)?;
            match json {
                true => println!("{}", serde_json::to_string_pretty(&shown)?),
                false => {
                    println!("{}", said(&shown));
                    // Beside the text, so that what is printed is the text and nothing else.
                    eprintln!("\n{}", remark(&shown));
                }
            }
        }
        ProfileCmd::Delete { id } => {
            let id = daemon.whole_id(id)?;
            daemon.call("DELETE", &format!("/{id}"), None)?;
            println!("Deleted the profile {id}.");
        }
    }
    Ok(())
}

struct Profiles {
    /// The address of the daemon's API.
    api: String,
}

impl Profiles {
    fn call(&self, method: &str, rest: &str, body: Option<&Value>) -> Result<Value> {
        let request = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}/profiles{rest}", self.api))
            .header("content-type", "application/json")
            .body(body.map(Value::to_string).unwrap_or_default().into_bytes())?;
        // An import reads every source file of the folder.
        let limit = if method == "POST" { 600 } else { 60 };
        let answer = agent(Duration::from_secs(limit))
            .run(request)
            .context("the Argus daemon did not answer")?;
        match read(answer) {
            Some((200, value)) => Ok(value),
            Some((_, value)) => match value["error"].as_str() {
                Some("no such endpoint") => bail!("the running Argus is older than this command: update it first"),
                error => bail!("{}", error.unwrap_or("the Argus daemon refused")),
            },
            None => bail!("the Argus daemon gave an answer that cannot be read"),
        }
    }

    /// The id that starts with `start`.
    fn whole_id(&self, start: &str) -> Result<String> {
        let all = self.call("GET", "", None)?;
        let ids = all["profiles"].as_array().into_iter().flatten();
        let found: Vec<&str> = ids
            .filter_map(|p| p["id"].as_str())
            .filter(|id| !start.is_empty() && id.starts_with(start))
            .collect();
        match found[..] {
            [id] => Ok(id.to_string()),
            [] => Err(anyhow!("there is no profile {start}. `argus profile list` shows them.")),
            _ => Err(anyhow!("several profiles start with {start}: {}", found.join(", "))),
        }
    }
}

/// `text` as a value in a query.
fn encoded(text: &str) -> String {
    let mut out = String::new();
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => out.push(byte as char),
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn percent(share: &Value) -> String {
    share.as_f64().map_or("-".to_string(), |s| format!("{:.0}%", 100.0 * s))
}

/// When it was recorded, with a star when only the time of the file is known.
fn recorded(profile: &Value) -> String {
    let at = profile["recorded_at"].as_i64().unwrap_or(0) / 1000;
    let star = if profile["time_of_file"] == true { "*" } else { "" };
    format!("{}{star}", local_time(at, false))
}

const STAR: &str = "* The time the file was last written: the profile does not say when it was recorded.";

fn imported(answer: &Value) -> String {
    let p = &answer["profile"];
    let word = |key: &str| p[key].as_str().unwrap_or_default().to_string();
    let what = if p["sampled"] == false {
        "stretches of time"
    } else {
        "samples"
    };
    let mut out = format!(
        "Imported \"{}\" as {}: {}, {} {what}, recorded {}.\n",
        word("title"),
        word("id"),
        word("format"),
        p["samples"],
        recorded(p)
    );
    out.push_str(&format!(
        "{} of it is in the code of this folder; {} of that is tied to a function.\n",
        percent(&p["own_share"]),
        percent(&p["tied_share"])
    ));
    for note in p["notes"].as_array().into_iter().flatten().filter_map(Value::as_str) {
        out.push_str(&format!("Note: {note}\n"));
    }
    if let Some(n) = answer["dropped"].as_u64().filter(|n| *n > 0) {
        out.push_str(&format!("Deleted {n} older: the newest 20 of a folder are kept.\n"));
    }
    out.push_str(&format!("\n{}\n\n{}\n", said(&answer["hot"]), remark(&answer["hot"])));
    out
}

fn listed(answer: &Value, folder: &str) -> String {
    let empty = Vec::new();
    let profiles = answer["profiles"].as_array().unwrap_or(&empty);
    if profiles.is_empty() {
        return format!("There is no profile of {folder}. `argus profile import --help` says how to record one.\n");
    }
    let mut out = format!(
        "{:<16}  {:<17}  {:>9}  {:>8}  Title\n",
        "ID", "Recorded", "Samples", "Own code"
    );
    for p in profiles {
        out.push_str(&format!(
            "{:<16}  {:<17}  {:>9}  {:>8}  {}\n",
            p["id"].as_str().unwrap_or_default(),
            recorded(p),
            p["samples"].as_u64().unwrap_or(0),
            percent(&p["own_share"]),
            p["title"].as_str().unwrap_or_default()
        ));
    }
    if profiles.iter().any(|p| p["time_of_file"] == true) {
        out.push_str(&format!("{STAR}\n"));
    }
    out
}

/// The text, or the reason why there is none.
fn said(hot: &Value) -> &str {
    hot["text"].as_str().or(hot["reason"].as_str()).unwrap_or_default()
}

/// Whether Codex gets the text at present.
fn remark(hot: &Value) -> String {
    if hot["text"].is_null() {
        return "Codex gets nothing from it.".to_string();
    }
    let does = match (
        hot["packs"].as_bool(),
        hot["profile_notes"].as_str().unwrap_or_default(),
    ) {
        (Some(false), _) => "Codex does not get it now: the setting inject_context is off.",
        (_, "on") => "Codex gets it with a message about speed.",
        (_, "trial") => "Codex gets it with half of the messages about speed: the setting profile_notes is \"trial\".",
        (_, "shadow") => "Codex does not get it now: the setting profile_notes is \"shadow\", so it is only counted.",
        _ => "Codex does not get it now: the setting profile_notes is off.",
    };
    format!("{} tokens. {does}", hot["tokens"])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_of_any_name_fits_into_a_query() {
        assert_eq!(encoded("/tmp/a b&c=d/\u{e4}%"), "/tmp/a%20b%26c%3Dd/%C3%A4%25");
    }

    #[test]
    fn the_remark_says_if_codex_gets_the_text() {
        let hot = |mode: &str, packs: bool| json!({ "text": "t", "tokens": 12, "profile_notes": mode, "packs": packs });
        for (mode, packs, expected) in [
            ("on", true, "12 tokens. Codex gets it with a message about speed."),
            (
                "on",
                false,
                "12 tokens. Codex does not get it now: the setting inject_context is off.",
            ),
            (
                "shadow",
                true,
                "12 tokens. Codex does not get it now: the setting profile_notes is \"shadow\", so it is only counted.",
            ),
            (
                "off",
                true,
                "12 tokens. Codex does not get it now: the setting profile_notes is off.",
            ),
        ] {
            assert_eq!(remark(&hot(mode, packs)), expected);
        }
        let none = json!({ "text": null, "reason": "There is no profile of this folder.", "profile_notes": "on" });
        assert_eq!(
            (said(&none), remark(&none).as_str()),
            ("There is no profile of this folder.", "Codex gets nothing from it.")
        );
    }

    #[test]
    fn a_list_marks_the_times_that_are_of_the_file() {
        let profile = |id: &str, of_file: bool| json!({ "id": id, "title": "t", "recorded_at": 0, "time_of_file": of_file, "samples": 7, "own_share": 0.5 });
        let list = listed(&json!({ "profiles": [profile("a", false), profile("b", true)] }), "/x");
        let lines: Vec<&str> = list.lines().collect();
        assert_eq!(lines.len(), 4);
        assert!(
            !lines[1].contains('*') && lines[2].contains('*') && lines[3] == STAR,
            "{list}"
        );
        assert!(listed(&json!({ "profiles": [] }), "/x").starts_with("There is no profile of /x."));
    }
}
