//! The agent as a whole: scripted answers of a stand-in provider, real git
//! repositories, a real database, and a `gh` that answers from files.

mod ask;
mod chat;
mod claims;
mod claude;
mod memory;
pub(crate) mod messages;
mod projects;
mod pulls;
mod reviews;
mod safety;
pub(crate) mod support;

use serde_json::{json, Value};
use support::{call, commit, git, repository, write};
use tempfile::TempDir;

const PAY: &str = "pub fn total(items: &[u64]) -> u64 {\n    items.iter().sum()\n}\n";
const PAY_NEW: &str =
    "pub fn total(items: &[u64]) -> u64 {\n    let first = items[0];\n    first + items[1..].iter().sum::<u64>()\n}\n";
const API: &str = "pub fn show(items: &[u64]) -> String {\n    total(items).to_string()\n}\n";

/// `main`, and `feat/x` with a change that fails for an empty list.
fn change() -> TempDir {
    let dir = repository(&[("src/pay.rs", PAY), ("src/api.rs", API)]);
    git(dir.path(), &["checkout", "-q", "-b", "feat/x"]);
    write(dir.path(), "src/pay.rs", PAY_NEW);
    commit(dir.path(), "Add the first item by itself\n\nIt is faster.");
    git(dir.path(), &["checkout", "-q", "main"]);
    dir
}

fn branches() -> Value {
    json!({ "kind": "branches", "base": "main", "head": "feat/x" })
}

/// The reads a review of [`change`] needs.
fn reads() -> Vec<Value> {
    vec![
        call("read_diff", json!({ "paths": ["src/pay.rs"] })),
        call("search_code", json!({ "pattern": "total(" })),
    ]
}

/// The finding of [`change`], with `other` values.
fn finding(other: Value) -> Value {
    let mut args = json!({
        "kind": "bug",
        "severity": "high",
        "title": "An empty list panics",
        "body": "`total(&[])` returned 0 and now panics at `items[0]`.",
        "file": "src/pay.rs",
        "line": 2,
        "side": "new",
        "quote": "    let first = items[0];",
        "confidence": "verified",
        "challenge": "Looked for a guard in `show`, its only caller: there is none.",
        "fix": "Keep `items.iter().sum()`.",
    });
    for (key, value) in other.as_object().unwrap() {
        args[key] = value.clone();
    }
    call("report_finding", args)
}

fn finish(verdict: &str) -> Value {
    call(
        "finish_review",
        json!({ "verdict": verdict, "summary": "It panics for an empty list." }),
    )
}
