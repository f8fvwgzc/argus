//! When a review may end. The order of the work (read, trace, then judge) is
//! kept here and not left to the model: `finish_review` is refused until the
//! runtime itself saw it happen.

use crate::git::{clean_path, Change};
use crate::review::{FindingState, Ledger, Review, Severity, Skipped, Verdict};
use crate::text::{cut, one_line};
use crate::tools::{fenced, Args};
use anyhow::{anyhow, bail, Result};
use serde_json::Value;

/// Unread files a refusal names.
const NAMED: usize = 30;
const MAX_SUMMARY_CHARS: usize = 12_000;

/// Text files that nothing calls: a change of only these needs no trace.
const PROSE: [&str; 8] = [".md", ".mdx", ".txt", ".rst", ".adoc", ".svg", ".csv", "license"];

/// An accepted verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Finish {
    pub verdict: Verdict,
    pub summary: String,
    pub skipped: Vec<Skipped>,
}

fn is_prose(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    PROSE.iter().any(|end| lower.ends_with(end))
}

/// The files the model says it skipped. A path that is no changed file is an
/// error: a typing mistake must not look like a decision.
fn named(args: &Args, changes: &[Change]) -> Result<Vec<Skipped>> {
    let mut skipped: Vec<Skipped> = Vec::new();
    for entry in args.0.get("skipped").and_then(Value::as_array).into_iter().flatten() {
        let entry = Args(entry);
        let given = entry.text("path")?;
        let reason = one_line(&entry.text("reason")?, 300);
        let folder = given.trim().ends_with('/');
        let path = clean_path(&given)?;
        let fits = |c: &&Change| {
            if folder {
                c.path.starts_with(&format!("{path}/"))
            } else {
                c.path == path || c.old_path.as_deref() == Some(path.as_str())
            }
        };
        let matched: Vec<&Change> = changes.iter().filter(fits).collect();
        if matched.is_empty() {
            bail!(
                "`{}` in `skipped` is not one of the changed files",
                one_line(&given, 200)
            );
        }
        for change in matched {
            if !skipped.iter().any(|s| s.path == change.path) {
                skipped.push(Skipped {
                    path: change.path.clone(),
                    reason: reason.clone(),
                });
            }
        }
    }
    Ok(skipped)
}

/// Accept the verdict of a call, or say what is missing. File names in a
/// refusal are data too, and stand in `fence`.
pub(crate) fn check(args: &Args, fence: &str, changes: &[Change], ledger: &Ledger, review: &Review) -> Result<Finish> {
    let verdict: Verdict = serde_json::from_value(Value::String(args.text("verdict")?.trim().to_string()))
        .map_err(|_| anyhow!("`verdict` must be one of approve, request_changes, revert, needs_info"))?;
    let summary = cut(args.text("summary")?.trim(), MAX_SUMMARY_CHARS);
    let mut skipped = named(args, changes)?;
    skipped.retain(|s| !ledger.read(&s.path));

    let unread: Vec<&Change> = changes
        .iter()
        .filter(|c| !c.generated && !c.binary && !ledger.read(&c.path))
        .filter(|c| !skipped.iter().any(|s| s.path == c.path))
        .collect();
    if !unread.is_empty() {
        let mut lines: Vec<String> = unread
            .iter()
            .take(NAMED)
            .map(|c| match ledger.diffs.get(&c.path).and_then(|d| d.missing()) {
                Some(line) if line > 1 => format!("- {} (its diff from line {line} on)", c.path),
                _ => format!("- {}", c.path),
            })
            .collect();
        if unread.len() > NAMED {
            lines.push(format!("- and {} more", unread.len() - NAMED));
        }
        bail!(
            "these changed files are not read yet; read them with read_diff, or name them in `skipped` with a reason:\n{}",
            fenced(fence, "files not read yet", &lines.join("\n"))
        );
    }
    let code_read = changes
        .iter()
        .any(|c| !c.generated && !c.binary && !is_prose(&c.path) && ledger.read(&c.path));
    if code_read && ledger.looks == 0 {
        bail!(
            "nothing beyond the diff was looked at. Trace what changed first: who calls or consumes it \
             (analyze_change_impact, find_consumers, search_code) and which tests cover it"
        );
    }
    if review.stage.checks == "fail" && !ledger.checks {
        bail!("the checks of this change fail: read them with ci_checks first");
    }
    judge(verdict, review)?;

    // What was left out without a word is said too.
    for change in changes
        .iter()
        .filter(|c| (c.generated || c.binary) && !ledger.read(&c.path))
    {
        if !skipped.iter().any(|s| s.path == change.path) {
            skipped.push(Skipped {
                path: change.path.clone(),
                reason: if change.binary { "binary file" } else { "generated file" }.to_string(),
            });
        }
    }
    Ok(Finish {
        verdict,
        summary,
        skipped,
    })
}

/// A verdict must fit the findings and the state of the change.
fn judge(verdict: Verdict, review: &Review) -> Result<()> {
    let stage = &review.stage;
    let mut open = review.findings.iter().filter(|f| f.state != FindingState::Dismissed);
    match verdict {
        Verdict::Approve => {
            if let Some(f) = open.find(|f| matches!(f.severity, Severity::Critical | Severity::High)) {
                bail!(
                    "approve does not fit the open finding {} ({}); withdraw or change it if it is wrong, or request changes",
                    f.id,
                    f.title
                );
            }
        }
        Verdict::RequestChanges if open.next().is_none() && stage.checks != "fail" => {
            bail!("request_changes needs a reported finding that says what must change");
        }
        Verdict::Revert if !stage.merged && stage.deployed.is_none() => {
            bail!("revert is for a change that is already merged or deployed, and this one is neither; use request_changes");
        }
        Verdict::Revert if open.next().is_none() && stage.checks != "fail" => {
            bail!("revert needs a reported finding that says what harm the change does");
        }
        _ => {}
    }
    Ok(())
}
