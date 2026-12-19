//! The tools that ask GitHub: the pull request, its checks, its deployments.

use super::{Answer, Args, Bench};
use crate::github::{log_tail, Bucket, Check, Deployment, GitHub, Pull};
use crate::review::Mark;
use crate::text::{cut, one_line, page, plural, PAGE_BYTES};
use anyhow::Result;

/// Failed jobs whose log is read, and the last lines kept of each.
const MAX_LOGS: usize = 3;
const LOG_LINES: usize = 80;
/// Characters of the text of a pull request and of a linked issue.
const PULL_CHARS: usize = 12_000;
const ISSUE_CHARS: usize = 4_000;

/// A pull request as text.
pub(crate) fn pull_text(pull: &Pull) -> String {
    let mut text = format!(
        "#{} {}\nauthor: {}\nstate: {}{}\nfrom {} into {}\nreview decision: {}\n\n{}\n",
        pull.number,
        one_line(&pull.title, 300),
        pull.author,
        pull.state.to_lowercase(),
        if pull.draft { ", draft" } else { "" },
        pull.head,
        pull.base,
        if pull.review_decision.is_empty() {
            "none"
        } else {
            &pull.review_decision
        },
        match pull.body.trim() {
            "" => "(it has no text)".to_string(),
            body => cut(body, PULL_CHARS),
        },
    );
    for issue in &pull.issues {
        text.push_str(&format!(
            "\n## Linked issue #{} {}\n{}\n",
            issue.number,
            one_line(&issue.title, 300),
            cut(issue.body.trim(), ISSUE_CHARS)
        ));
    }
    text
}

pub(super) fn pr_info(bench: &Bench, args: &Args) -> Result<Answer> {
    let asked = args.number("number")?.map(|n| n as u64);
    let Some(number) = asked.or(bench.pull) else {
        return Ok(Answer::plain(
            "This review is not of a pull request: the commits say what the change is for. Give a number to read one.",
        ));
    };
    let pull = bench.github()?.pull(number)?;
    Ok(bench.data(&format!("pull request #{number}"), &pull_text(&pull), ""))
}

fn check_line(check: &Check) -> String {
    let mut line = format!("{}  {}", check.bucket.name(), one_line(&check.name, 120));
    for part in [&check.workflow, &check.description] {
        if !part.is_empty() {
            line.push_str(&format!("  ({})", one_line(part, 120)));
        }
    }
    line
}

pub(super) fn ci_checks(bench: &Bench) -> Result<Answer> {
    let github = bench.github()?;
    let checks = match bench.pull {
        Some(number) => github.pull_checks(number)?,
        None => github.commit_checks(&bench.scope.head_commit)?,
    };
    let state = Bucket::of_all(checks.iter().map(|c| c.bucket));
    let mark = Mark::Checks(state.name().to_string());
    if checks.is_empty() {
        let text = "The change has no checks: nothing tested it, as far as GitHub knows.";
        return Ok(Answer::plain(text).marked(mark));
    }
    let mut body: String = checks.iter().map(|c| check_line(c) + "\n").collect();
    let failed: Vec<&Check> = checks.iter().filter(|c| c.bucket == Bucket::Fail).collect();
    for check in failed.iter().take(MAX_LOGS) {
        body.push_str(&format!("\n## End of the log of {}\n", one_line(&check.name, 120)));
        match github.failed_log(check) {
            Ok(log) => {
                let room = (PAGE_BYTES / MAX_LOGS).min(PAGE_BYTES.saturating_sub(body.len()));
                body.push_str(&page(&log_tail(&log, LOG_LINES), 1, room).text);
            }
            Err(e) => body.push_str(&format!("not available: {e:#}\n")),
        }
    }
    let mut note = format!("Together: {}.", state.name());
    if failed.len() > MAX_LOGS {
        note.push_str(&format!(
            " The logs of {} more failed checks are not shown.",
            failed.len() - MAX_LOGS
        ));
    }
    if bench.scope.uncommitted > 0 {
        note.push_str(" They ran on the last commit, without the uncommitted changes.");
    }
    Ok(bench.data("checks of the change", &body, &note).marked(mark))
}

/// The environment to name when the change runs in several: production first.
fn main_environment(deployments: &[&Deployment]) -> Option<String> {
    let production = |d: &&&Deployment| d.environment.to_lowercase().contains("prod");
    deployments
        .iter()
        .find(production)
        .or(deployments.first())
        .map(|d| d.environment.clone())
}

/// Deployments of the change itself, then those of other commits that hold it.
fn of_change(bench: &Bench, github: &dyn GitHub) -> Result<(Vec<Deployment>, usize)> {
    let commit = bench.scope.merge_commit.as_ref().unwrap_or(&bench.scope.head_commit);
    let mut found = github.deployments(commit)?;
    if found.iter().any(|d| d.state == "success") {
        return Ok((found, 0));
    }
    let mut unknown = 0;
    for d in github.deployments("")? {
        if d.sha == *commit {
            continue;
        }
        if !bench.repo.has_commit(&d.sha) {
            unknown += 1;
        } else if bench.repo.contains(&d.sha, commit) {
            found.push(d);
        }
    }
    Ok((found, unknown))
}

pub(super) fn deployments(bench: &Bench) -> Result<Answer> {
    let (found, unknown) = of_change(bench, bench.github()?)?;
    let running: Vec<&Deployment> = found.iter().filter(|d| d.state == "success").collect();
    let mark = Mark::Deployed(main_environment(&running));
    let unknown = match unknown {
        0 => String::new(),
        n => format!(
            " {} of the newest are of commits this repository does not have, so whether they hold the change is unknown.",
            plural(n, "deployment")
        ),
    };
    if found.is_empty() {
        let text = format!("GitHub knows no deployment that holds this change.{unknown}");
        return Ok(Answer::plain(text).marked(mark));
    }
    let body: String = found
        .iter()
        .map(|d| {
            format!(
                "{}  {}  commit {}  {}  {}\n",
                one_line(&d.environment, 80),
                d.state,
                super::code::short(&d.sha),
                argus_memory::date(d.at),
                one_line(&d.url, 200)
            )
        })
        .collect();
    let note = match &running[..] {
        [] => format!("None of them succeeded.{unknown}"),
        _ => format!("The change is live where the state is success.{unknown}"),
    };
    Ok(bench.data("deployments", &body, &note).marked(mark))
}
