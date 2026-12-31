//! What the graph tools answer to the agent of another member, about one repository here.
//!
//! The answer is of the graph of exactly the folder that agent works in. No other graph stands
//! in for it, as one does for this user's own agents: that would be another project of this
//! user, or a checkout with work nobody shared. Every argument that can name a file or a
//! folder is looked at before the graph sees it. The disk is not asked about a path that is
//! refused, so an answer never tells what else is on this computer.

use super::{lock, lock_within, Daemon, RepoState, MCP_LOCK_WAIT};
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

/// How long a call waits for the graph of a folder that was only just made. A small repository
/// is ready by then; for a larger one the agent reads the files meanwhile.
const FIRST: Duration = Duration::from_secs(8);
const NOT_READY: &str = "The graph of this repository is not ready yet. Use search_text and read_file meanwhile.";
const NO_GRAPH: &str = "This repository has no graph. Use search_text and read_file.";
const OUTSIDE: &str =
    "Only this repository can be asked. Give a file by its path from the folder of the repository, such as \
     src/a.ts, and an endpoint with its method, such as POST /orders.";
/// Arguments no graph tool has. An agent that gives one means another place.
const PLACES: [&str; 8] = [
    "repo",
    "repository",
    "project",
    "workspace",
    "root",
    "cwd",
    "folder",
    "directory",
];
/// Arguments with words and not with a name. They are only looked up in the graph.
const WORDS: [&str; 5] = ["question", "query", "task", "q", "prompt"];

impl Daemon {
    /// An error is a sentence for the agent that asks. See [`argus_team::Host::graph_tool`].
    pub(super) fn graph_for_guest(&self, folder: &Path, name: &str, args: &Value) -> Result<String, String> {
        let name = argus_mcp::tool_name(name);
        if argus_mcp::MEMORY_TOOLS.contains(&name.as_str()) {
            return Err(argus_mcp::MEMORY_CLOSED.trim_end().to_string());
        }
        if !argus_mcp::tools().iter().any(|tool| tool.name == name) {
            return Err("There is no such tool of the graph.".to_string());
        }
        let root = folder.canonicalize().map_err(|_| NO_GRAPH.to_string())?;
        let mut folders = vec![root.clone(), folder.to_path_buf()];
        // The longer one first: `/tmp/x` is a part of `/private/tmp/x`.
        folders.sort_by_key(|folder| std::cmp::Reverse(folder.as_os_str().len()));
        let args = inside(&folders, &argus_mcp::arguments(&json!({ "arguments": args })))?;
        let known = lock(&self.repos).get(&root).cloned();
        let repo = match known {
            Some(repo) => repo,
            None => {
                // Not a folder in a repository: the graph would be that of the one around it.
                let daemon = self.me.upgrade().filter(|_| root.join(".git").exists());
                let begun = daemon.and_then(|daemon| daemon.start_first_index(&root));
                let begun = begun.filter(|begun| *begun == root).ok_or(NO_GRAPH)?;
                lock(&self.repos).get(&begun).cloned().ok_or(NOT_READY)?
            }
        };
        if self.wait_ready(&root, FIRST).is_none() {
            let failed = lock_within(&repo.state, Duration::from_millis(100));
            return Err(match failed.as_deref() {
                Some(RepoState::Failed(_)) => NO_GRAPH.to_string(),
                _ => NOT_READY.to_string(),
            });
        }
        let Some(mut state) = lock_within(&repo.state, MCP_LOCK_WAIT) else {
            return Err("The graph of this repository is busy. Ask again in a moment.".to_string());
        };
        let RepoState::Ready(server) = &mut *state else {
            return Err(NOT_READY.to_string());
        };
        server.set_cwd(Some(root.clone()));
        server.set_for_others(true);
        // Without a name for who asks: nothing is "as before" to an agent of another computer.
        let answer = server.call_in(None, &name, &args);
        drop(state);
        let clean = |text: &str| without_folder(&folders, &argus_index::withhold("answer.md", text));
        match answer {
            Ok(text) => Ok(clean(&text)),
            Err(error) => Err(clean(&format!("{error:#}"))),
        }
    }
}

impl Daemon {
    /// The folder was removed: it goes off the list of folders with a graph, and its graph with it.
    pub(super) fn forget_folder(&self, folder: &Path) {
        // The list has the real path. The folder is gone, what it was in is mostly there.
        let real = folder.ancestors().skip(1).find_map(|dir| {
            let rest = folder.strip_prefix(dir).ok()?;
            Some(dir.canonicalize().ok()?.join(rest))
        });
        let root = real.unwrap_or_else(|| folder.to_path_buf());
        if root.exists() {
            return;
        }
        if lock(&self.repos).contains_key(&root) {
            self.remove_repo(&root);
        }
        // An error: there was no graph.
        let _ = self.delete_graph(Some(&root), None);
    }
}

/// `text` with the paths of this computer as paths from the folder of the repository.
fn without_folder(folders: &[PathBuf], text: &str) -> String {
    let mut text = text.to_string();
    for folder in folders {
        let folder = folder.to_string_lossy();
        text = text.replace(&format!("{folder}/"), "");
        text = text.replace(folder.as_ref(), "this repository");
    }
    text
}

/// The arguments with every path as one from the folder of the repository, or why not.
fn inside(folders: &[PathBuf], args: &Value) -> Result<Value, String> {
    if let Value::Object(map) = args {
        let says = |value: &Value| !(value.is_null() || value.as_str().is_some_and(|text| text.trim().is_empty()));
        if map
            .iter()
            .any(|(key, value)| PLACES.contains(&key.to_lowercase().as_str()) && says(value))
        {
            return Err(OUTSIDE.to_string());
        }
        let one = |(key, value): (&String, &Value)| {
            let value = match value {
                Value::String(words) if WORDS.contains(&key.to_lowercase().as_str()) => {
                    json!(without_folder(folders, words))
                }
                value => checked(folders, value)?,
            };
            Ok((key.clone(), value))
        };
        return Ok(Value::Object(map.iter().map(one).collect::<Result<_, String>>()?));
    }
    checked(folders, args)
}

fn checked(folders: &[PathBuf], value: &Value) -> Result<Value, String> {
    Ok(match value {
        Value::String(text) => json!(name_inside(folders, text).ok_or(OUTSIDE)?),
        Value::Array(list) => {
            let list: Result<Vec<Value>, String> = list.iter().map(|one| checked(folders, one)).collect();
            json!(list?)
        }
        Value::Object(_) => inside(folders, value)?,
        other => other.clone(),
    })
}

/// A file, a symbol or an endpoint as it is looked up; `None` when it names another place.
/// Only its letters are looked at, never the disk.
fn name_inside(folders: &[PathBuf], text: &str) -> Option<String> {
    let name = text.trim();
    let name = name.trim_matches(['`', '"', '\'', '<', '>']);
    // `POST /orders` is an endpoint, and has nothing of a path of this computer.
    let endpoint = name.split_once(' ').filter(|(method, path)| {
        let is_method = method.len() >= 3 && method.bytes().all(|byte| byte.is_ascii_uppercase());
        is_method && path.trim_start().starts_with('/')
    });
    let path = endpoint.map_or(name, |(_, path)| path.trim_start());
    if path.split(['/', '\\']).any(|part| part.trim() == "..") {
        return None;
    }
    if endpoint.is_some() {
        return Some(name.to_string());
    }
    let own = folders
        .iter()
        .find_map(|folder| Path::new(name).strip_prefix(folder).ok());
    if let Some(own) = own {
        let is_plain = own.components().all(|part| matches!(part, Component::Normal(_)));
        return is_plain.then(|| own.to_string_lossy().into_owned());
    }
    let mut letters = name.chars();
    let drive = letters.next().is_some_and(|first| first.is_ascii_alphabetic())
        && letters.next() == Some(':')
        && letters.next().is_some_and(|third| matches!(third, '/' | '\\'));
    let home = name == "~" || (name.starts_with('~') && name.contains(['/', '\\']));
    let address = name.to_ascii_lowercase().starts_with("file:");
    let elsewhere = name.starts_with(['/', '\\']) || drive || home || address;
    (!elsewhere).then(|| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folders() -> Vec<PathBuf> {
        vec!["/h/bat/cart-demo".into(), "/private/h/bat/cart-demo".into()]
    }

    #[test]
    fn a_name_stays_in_the_repository() {
        let name = |text: &str| name_inside(&folders(), text);
        for same in [
            "src/a.ts",
            "src/a.ts:10",
            "Cart::total",
            "~Cart",
            "POST /orders",
            "GET /orders/{id}",
            "table orders",
            "a..b",
            "",
        ] {
            assert_eq!(name(same).as_deref(), Some(same));
        }
        assert_eq!(name("/h/bat/cart-demo/src/a.ts").as_deref(), Some("src/a.ts"));
        assert_eq!(name("`/private/h/bat/cart-demo/a.ts`").as_deref(), Some("a.ts"));
        for other in [
            "/h/bat/cart-demo-2/a.ts",
            "/h/bat/other/a.ts",
            "/etc/passwd",
            "/",
            "../other/a.ts",
            "src/../../other/a.ts",
            "src\\..\\..\\a.ts",
            "/h/bat/cart-demo/../other/a.ts",
            "GET /../../etc/passwd",
            "~/notes.md",
            "~bat/notes.md",
            "~",
            "C:\\Users\\bat",
            "c:/Users/bat",
            "\\\\server\\share",
            "file:///etc/passwd",
            "`/etc/passwd`",
            " /etc/passwd",
        ] {
            assert_eq!(name(other), None, "{other}");
        }
    }

    #[test]
    fn every_argument_is_looked_at() {
        let args = |args: Value| inside(&folders(), &args);
        let fine = json!({ "symbols": ["total", "/h/bat/cart-demo/a.ts"], "budget": 400, "question": "Why does /etc/x fail?" });
        let same = json!({ "symbols": ["total", "a.ts"], "budget": 400, "question": "Why does /etc/x fail?" });
        assert_eq!(args(fine), Ok(same));
        for wrong in [
            json!("/etc/passwd"),
            json!(["a.ts", "../b.ts"]),
            json!({ "symbols": ["total", "/h/bat/other/a.ts"] }),
            json!({ "file": "/h/bat/other/a.ts" }),
            json!({ "target": { "file": ["../b.ts"] } }),
            json!({ "why": "/h/bat/other" }),
            json!({ "query": ["../other"] }),
            json!({ "file": "a.ts", "repo": "other" }),
            json!({ "query": "total", "Root": "/h/bat/other" }),
        ] {
            assert_eq!(args(wrong.clone()), Err(OUTSIDE.to_string()), "{wrong}");
        }
        // A place that is left empty is none.
        assert!(args(json!({ "file": "a.ts", "repo": "", "cwd": null })).is_ok());
    }

    #[test]
    fn an_answer_has_no_folder_of_this_computer() {
        let said = "In /h/bat/cart-demo/a.ts and /private/h/bat/cart-demo.";
        let shorter: Vec<PathBuf> = folders().into_iter().rev().collect();
        assert_eq!(without_folder(&shorter, said), "In a.ts and this repository.");
    }
}
