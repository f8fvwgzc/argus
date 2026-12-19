//! A review as GitHub gets it, when the user presses the button. The agent
//! itself has no way to post.

use crate::git::{DiffLine, Repo};
use crate::process::Cancel;
use crate::review::{name_of, Finding, FindingState, Review, Scope, Side, Target};
use crate::text::one_line;
use anyhow::{bail, Result};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::path::Path;

/// Lines of context GitHub shows around a change: a comment elsewhere is refused.
const CONTEXT: usize = 3;
/// GitHub takes 65,536 characters.
const MAX_BODY: usize = 60_000;

/// A review ready to be sent.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Draft {
    pub number: u64,
    pub body: String,
    pub comments: Vec<Value>,
}

/// `text` with every `@name` outside code broken by an invisible character.
/// Text the agent read must not be able to notify people in the user's name.
fn without_mentions(text: &str) -> String {
    let parts: Vec<String> = text
        .split('`')
        .enumerate()
        .map(|(i, part)| match i % 2 {
            0 => part.replace('@', "@\u{200b}"),
            _ => part.to_string(),
        })
        .collect();
    parts.join("`")
}

fn finding_text(f: &Finding) -> String {
    let mut text = format!(
        "**{}** ({} {})\n\n{}",
        one_line(&f.title, 200),
        name_of(f.severity),
        name_of(f.kind),
        f.body
    );
    if !f.fix.trim().is_empty() {
        text.push_str(&format!("\n\n**Fix:** {}", f.fix.trim()));
    }
    let confidence = name_of(f.confidence);
    if confidence != "verified" {
        text.push_str(&format!("\n\nConfidence: {confidence}."));
    }
    without_mentions(&text)
}

/// The lines of a changed file that a comment may be on, as (side, line).
fn commentable(repo: &Repo, scope: &Scope, files: &HashSet<&str>) -> Result<BTreeMap<String, HashSet<(bool, usize)>>> {
    let mut found = BTreeMap::new();
    for change in repo.changes(&scope.base, &scope.head)? {
        let old = change.old_path.as_deref();
        if !files.contains(change.path.as_str()) && !old.is_some_and(|o| files.contains(o)) {
            continue;
        }
        let mut lines = HashSet::new();
        for line in repo.diff(&scope.base, &scope.head, &change, CONTEXT)? {
            match line {
                DiffLine::Hunk(_) => {}
                DiffLine::Added(n, _) => {
                    lines.insert((true, n));
                }
                DiffLine::Removed(n, _) => {
                    lines.insert((false, n));
                }
                DiffLine::Same(old, new, _) => {
                    lines.insert((false, old));
                    lines.insert((true, new));
                }
            }
        }
        found.insert(change.path, lines);
    }
    Ok(found)
}

/// The text of `review` for its pull request. Dismissed findings are left out.
pub(crate) fn draft(root: &Path, review: &Review, scope: &Scope) -> Result<Draft> {
    let Target::Pr { number } = review.target else {
        bail!("only the review of a pull request can be posted");
    };
    let Some(verdict) = review.verdict else {
        bail!("the review has no verdict yet");
    };
    let open: Vec<&Finding> = review
        .findings
        .iter()
        .filter(|f| f.state != FindingState::Dismissed)
        .collect();
    let files: HashSet<&str> = open.iter().map(|f| f.file.as_str()).collect();
    let lines = commentable(&Repo::new(root, Cancel::default()), scope, &files)?;

    let mut comments = Vec::new();
    let mut elsewhere = String::new();
    for f in open {
        let new = f.side == Side::New;
        if lines.get(&f.file).is_some_and(|l| l.contains(&(new, f.line))) {
            let side = if new { "RIGHT" } else { "LEFT" };
            comments.push(json!({ "path": f.file, "line": f.line, "side": side, "body": finding_text(f) }));
        } else {
            elsewhere.push_str(&format!("\n\n`{}:{}` {}", f.file, f.line, finding_text(f)));
        }
    }
    let mut body = format!("**{}**\n\n{}", verdict.words(), without_mentions(review.summary.trim()));
    if !elsewhere.is_empty() {
        body.push_str("\n\n### On lines outside the diff");
        body.push_str(&elsewhere);
    }
    if !review.skipped.is_empty() {
        body.push_str("\n\n### Not read\n");
        for s in &review.skipped {
            let reason = without_mentions(&s.reason);
            body.push_str(&format!("\n- `{}`: {reason}", s.path));
        }
    }
    let commit = scope.head.get(..10).unwrap_or(&scope.head);
    body.push_str(&format!("\n\n_Written by the Argus review agent for {commit}._"));
    Ok(Draft {
        number,
        body: crate::text::cut(&body, MAX_BODY),
        comments,
    })
}

impl Draft {
    /// `GET reviews/<id>/github`.
    pub(crate) fn json(&self) -> Value {
        json!({ "event": "COMMENT", "body": self.body, "comments": self.comments })
    }

    /// What GitHub gets, on the commit that was reviewed.
    pub(crate) fn payload(&self, event: &str, commit: &str) -> Value {
        json!({ "commit_id": commit, "event": event, "body": self.body, "comments": self.comments })
    }
}

/// The event to send, checked: GitHub knows more than these three.
pub(crate) fn event(body: &Value) -> Result<&'static str> {
    match body.get("event").and_then(Value::as_str) {
        Some("COMMENT") => Ok("COMMENT"),
        Some("REQUEST_CHANGES") => Ok("REQUEST_CHANGES"),
        Some("APPROVE") => Ok("APPROVE"),
        _ => bail!("`event` must be COMMENT, REQUEST_CHANGES or APPROVE"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_is_notified_by_a_quoted_name() {
        assert_eq!(
            without_mentions("ask @someone, see `@Override` and\n```\n@Test\n```\n@team"),
            "ask @\u{200b}someone, see `@Override` and\n```\n@Test\n```\n@\u{200b}team"
        );
    }

    #[test]
    fn events() {
        assert_eq!(event(&json!({ "event": "APPROVE" })).unwrap(), "APPROVE");
        for bad in [
            json!({}),
            json!({ "event": "MERGE" }),
            json!({ "event": "approve" }),
            Value::Null,
        ] {
            assert!(event(&bad).is_err());
        }
    }
}
