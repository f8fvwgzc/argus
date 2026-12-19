//! GitHub, behind a trait so that a GitHub App can take the place of the
//! user's `gh` CLI later. Everything reads, but [`GitHub::post_review`],
//! which only the user's own call reaches (no tool of the agent does).

use crate::process::{run, Cancel, Output};
use crate::text::{iso_secs, one_line};
use anyhow::{anyhow, bail, Context, Result};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const READ: Duration = Duration::from_secs(45);
const PULL_LIST: &str = "number,title,author,baseRefName,headRefName,url,isDraft,updatedAt,statusCheckRollup";
const PULL_VIEW: &str = "number,title,body,author,baseRefName,baseRefOid,headRefName,headRefOid,url,state,isDraft,\
mergedAt,mergeCommit,reviewDecision,closingIssuesReferences,statusCheckRollup";
/// Linked issues read with a pull request.
const MAX_ISSUES: usize = 3;
/// Deployments whose state is asked for, each with a request of its own.
const MAX_DEPLOYMENTS: usize = 8;

/// The state of one check, or of all of them together.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Bucket {
    Pass,
    Fail,
    Pending,
    None,
}

impl Bucket {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Bucket::Pass => "pass",
            Bucket::Fail => "fail",
            Bucket::Pending => "pending",
            Bucket::None => "none",
        }
    }

    /// One failure fails them all; skipped checks do not count.
    pub(crate) fn of_all(states: impl IntoIterator<Item = Bucket>) -> Bucket {
        let mut all = Bucket::None;
        for state in states {
            all = match (all, state) {
                (Bucket::Fail, _) | (_, Bucket::Fail) => Bucket::Fail,
                (Bucket::Pending, _) | (_, Bucket::Pending) => Bucket::Pending,
                (Bucket::Pass, _) | (_, Bucket::Pass) => Bucket::Pass,
                _ => Bucket::None,
            };
        }
        all
    }

    /// From the words of GitHub's API, of `gh pr checks` or of the old commit statuses.
    fn parse(word: &str) -> Bucket {
        match word.to_ascii_lowercase().as_str() {
            "pass" | "success" | "neutral" => Bucket::Pass,
            "fail" | "failure" | "error" | "cancel" | "cancelled" | "timed_out" | "action_required"
            | "startup_failure" | "stale" => Bucket::Fail,
            "skipping" | "skipped" | "" => Bucket::None,
            _ => Bucket::Pending,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Check {
    pub name: String,
    pub workflow: String,
    pub bucket: Bucket,
    pub description: String,
    /// Where its log is, when GitHub Actions ran it.
    pub link: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Issue {
    pub number: u64,
    pub title: String,
    pub body: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Pull {
    pub number: u64,
    pub title: String,
    pub body: String,
    pub author: String,
    pub base: String,
    pub base_sha: String,
    pub head: String,
    pub head_sha: String,
    pub url: String,
    /// `OPEN`, `CLOSED` or `MERGED`.
    pub state: String,
    pub draft: bool,
    /// Unix seconds.
    pub updated_at: i64,
    pub merge_commit: Option<String>,
    pub review_decision: String,
    pub issues: Vec<Issue>,
    pub checks: Bucket,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Deployment {
    pub environment: String,
    pub sha: String,
    /// The newest state: `success`, `failure`, `in_progress`, …
    pub state: String,
    pub url: String,
    pub at: i64,
}

pub(crate) trait GitHub: Send + Sync {
    /// The account `gh` is signed in with.
    fn login(&self) -> Option<String>;
    /// The open pull requests.
    fn pulls(&self) -> Result<Vec<Pull>>;
    /// One pull request with its linked issues.
    fn pull(&self, number: u64) -> Result<Pull>;
    fn pull_checks(&self, number: u64) -> Result<Vec<Check>>;
    /// The checks of a commit that belongs to no pull request we know.
    fn commit_checks(&self, sha: &str) -> Result<Vec<Check>>;
    /// The log of a failed check, when it can be read.
    fn failed_log(&self, check: &Check) -> Result<String>;
    /// Deployments of exactly this commit, or ("") the newest of any, newest first.
    fn deployments(&self, sha: &str) -> Result<Vec<Deployment>>;
    /// Post one review; returns its address.
    fn post_review(&self, number: u64, review: &Value) -> Result<String>;
}

/// The `gh` CLI, run in the project's folder with the user's own sign-in.
pub(crate) struct Gh {
    pub program: PathBuf,
    pub root: PathBuf,
    pub cancel: Cancel,
}

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn is_sha(sha: &str) -> bool {
    (40..=64).contains(&sha.len()) && sha.chars().all(|c| c.is_ascii_hexdigit())
}

/// The digits after `marker` in an address: `…/runs/<n>/job/<n>`.
fn number_after(link: &str, marker: &str) -> Option<String> {
    let rest = &link[link.find(marker)? + marker.len()..];
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    (!digits.is_empty()).then_some(digits)
}

impl Gh {
    pub(crate) fn new(program: &Path, root: &Path, cancel: Cancel) -> Gh {
        Gh {
            program: program.to_path_buf(),
            root: root.to_path_buf(),
            cancel,
        }
    }

    fn output(&self, args: &[&str], stdin: Option<Vec<u8>>) -> Result<Output> {
        let mut cmd = Command::new(&self.program);
        cmd.args(args)
            .current_dir(&self.root)
            .env("PATH", argus_core::programs::path_for(&self.program))
            .env("GH_PROMPT_DISABLED", "1")
            .env("GH_NO_UPDATE_NOTIFIER", "1")
            .env("GH_SPINNER_DISABLED", "1")
            .env("GH_PAGER", "cat")
            .env("NO_COLOR", "1")
            .env("GIT_OPTIONAL_LOCKS", "0")
            .env("GIT_TERMINAL_PROMPT", "0")
            .env_remove("GH_REPO")
            .env_remove("GH_DEBUG")
            .env_remove("DEBUG");
        let what = format!("gh {}", args.iter().take(2).copied().collect::<Vec<_>>().join(" "));
        run(cmd, &what, stdin, READ, &self.cancel)
    }

    /// The JSON a command prints; an error carries gh's own words.
    fn json(&self, args: &[&str]) -> Result<Value> {
        self.json_with(args, None)
    }

    fn json_with(&self, args: &[&str], stdin: Option<Vec<u8>>) -> Result<Value> {
        let out = self.output(args, stdin)?;
        if !out.ok {
            // `gh api` prints GitHub's answer, with the reasons, on stdout.
            let detail = serde_json::from_slice::<Value>(&out.stdout)
                .ok()
                .and_then(|v| v.get("errors").map(|e| one_line(&e.to_string(), 300)))
                .map(|e| format!(" {e}"))
                .unwrap_or_default();
            bail!("gh: {}{detail}", one_line(&out.stderr, 400));
        }
        serde_json::from_slice(&out.stdout).context("gh gave an answer that is not JSON")
    }

    fn api(&self, endpoint: &str) -> Result<Value> {
        self.json(&["api", endpoint])
    }

    fn issues(&self, pull: &Value) -> Vec<Issue> {
        let linked = pull.get("closingIssuesReferences").and_then(Value::as_array);
        linked
            .into_iter()
            .flatten()
            .filter_map(|i| i.get("url").and_then(Value::as_str))
            .filter(|url| url.starts_with("https://"))
            .take(MAX_ISSUES)
            .filter_map(|url| self.json(&["issue", "view", url, "--json", "number,title,body"]).ok())
            .map(|i| Issue {
                number: i.get("number").and_then(Value::as_u64).unwrap_or(0),
                title: text(&i, "title"),
                body: text(&i, "body"),
            })
            .collect()
    }
}

/// All checks of a `statusCheckRollup` together: check runs have a status and
/// a conclusion, commit statuses have a state.
fn rollup(pull: &Value) -> Bucket {
    let checks = pull.get("statusCheckRollup").and_then(Value::as_array);
    Bucket::of_all(checks.into_iter().flatten().map(run_state))
}

fn run_state(check: &Value) -> Bucket {
    let status = text(check, "status");
    if status.is_empty() {
        Bucket::parse(&text(check, "state"))
    } else if status.eq_ignore_ascii_case("completed") {
        Bucket::parse(&text(check, "conclusion"))
    } else {
        Bucket::Pending
    }
}

fn pull_of(v: &Value) -> Pull {
    Pull {
        number: v.get("number").and_then(Value::as_u64).unwrap_or(0),
        title: text(v, "title"),
        body: text(v, "body"),
        author: v.get("author").map(|a| text(a, "login")).unwrap_or_default(),
        base: text(v, "baseRefName"),
        base_sha: text(v, "baseRefOid"),
        head: text(v, "headRefName"),
        head_sha: text(v, "headRefOid"),
        url: text(v, "url"),
        state: text(v, "state"),
        draft: v.get("isDraft").and_then(Value::as_bool).unwrap_or(false),
        updated_at: iso_secs(&text(v, "updatedAt")),
        merge_commit: v.get("mergeCommit").map(|m| text(m, "oid")).filter(|sha| is_sha(sha)),
        review_decision: text(v, "reviewDecision"),
        issues: Vec::new(),
        checks: rollup(v),
    }
}

impl GitHub for Gh {
    fn login(&self) -> Option<String> {
        let user = self.api("user").ok()?;
        Some(text(&user, "login")).filter(|l| !l.is_empty())
    }

    fn pulls(&self) -> Result<Vec<Pull>> {
        let list = self.json(&["pr", "list", "--limit", "50", "--json", PULL_LIST])?;
        Ok(list.as_array().into_iter().flatten().map(pull_of).collect())
    }

    fn pull(&self, number: u64) -> Result<Pull> {
        let view = self.json(&["pr", "view", &number.to_string(), "--json", PULL_VIEW])?;
        let mut pull = pull_of(&view);
        pull.issues = self.issues(&view);
        Ok(pull)
    }

    fn pull_checks(&self, number: u64) -> Result<Vec<Check>> {
        let fields = "bucket,name,state,link,workflow,description";
        let out = self.output(&["pr", "checks", &number.to_string(), "--json", fields], None)?;
        // gh also ends with an error code when a check failed (1) or runs (8):
        // the answer on stdout counts.
        let Ok(list) = serde_json::from_slice::<Value>(&out.stdout) else {
            if out.ok || out.stderr.contains("no checks reported") {
                return Ok(Vec::new());
            }
            bail!("gh: {}", one_line(&out.stderr, 400));
        };
        Ok(list
            .as_array()
            .into_iter()
            .flatten()
            .map(|c| Check {
                name: text(c, "name"),
                workflow: text(c, "workflow"),
                bucket: Bucket::parse(&text(c, "bucket")),
                description: text(c, "description"),
                link: text(c, "link"),
            })
            .collect())
    }

    fn commit_checks(&self, sha: &str) -> Result<Vec<Check>> {
        if !is_sha(sha) {
            bail!("no commit to ask for");
        }
        let runs = self.api(&format!(
            "repos/{{owner}}/{{repo}}/commits/{sha}/check-runs?per_page=100"
        ))?;
        let status = self.api(&format!("repos/{{owner}}/{{repo}}/commits/{sha}/status?per_page=100"))?;
        let runs = runs.get("check_runs").and_then(Value::as_array).into_iter().flatten();
        let statuses = status.get("statuses").and_then(Value::as_array).into_iter().flatten();
        let mut checks: Vec<Check> = runs
            .map(|c| Check {
                name: text(c, "name"),
                workflow: c.get("app").map(|a| text(a, "name")).unwrap_or_default(),
                bucket: run_state(c),
                description: c.get("output").map(|o| text(o, "title")).unwrap_or_default(),
                link: text(c, "html_url"),
            })
            .collect();
        checks.extend(statuses.map(|s| Check {
            name: text(s, "context"),
            workflow: String::new(),
            bucket: run_state(s),
            description: text(s, "description"),
            link: text(s, "target_url"),
        }));
        Ok(checks)
    }

    fn failed_log(&self, check: &Check) -> Result<String> {
        let job = number_after(&check.link, "/job/");
        let run = number_after(&check.link, "/runs/");
        let args: Vec<&str> = match (&job, &run) {
            (Some(job), _) => vec!["run", "view", "--job", job, "--log-failed"],
            (None, Some(run)) => vec!["run", "view", run, "--log-failed"],
            _ => bail!(
                "GitHub Actions did not run it, so its log is not here: {}",
                one_line(&check.link, 200)
            ),
        };
        let out = self.output(&args, None)?;
        if !out.ok {
            bail!("gh: {}", one_line(&out.stderr, 300));
        }
        Ok(out.text())
    }

    fn deployments(&self, sha: &str) -> Result<Vec<Deployment>> {
        let filter = match sha {
            "" => String::new(),
            sha if is_sha(sha) => format!("sha={sha}&"),
            _ => bail!("no commit to ask for"),
        };
        let list = self.api(&format!(
            "repos/{{owner}}/{{repo}}/deployments?{filter}per_page={MAX_DEPLOYMENTS}"
        ))?;
        let list = list
            .as_array()
            .ok_or_else(|| anyhow!("gh gave no list of deployments"))?;
        let mut deployments = Vec::new();
        for d in list.iter().take(MAX_DEPLOYMENTS) {
            let Some(id) = d.get("id").and_then(Value::as_u64) else {
                continue;
            };
            // Newest state first.
            let states = self.api(&format!(
                "repos/{{owner}}/{{repo}}/deployments/{id}/statuses?per_page=1"
            ))?;
            let newest = states.get(0).cloned().unwrap_or(Value::Null);
            deployments.push(Deployment {
                environment: text(d, "environment"),
                sha: text(d, "sha"),
                state: match text(&newest, "state") {
                    s if s.is_empty() => "unknown".to_string(),
                    s => s,
                },
                url: text(&newest, "environment_url"),
                at: iso_secs(&text(d, "created_at")),
            });
        }
        Ok(deployments)
    }

    fn post_review(&self, number: u64, review: &Value) -> Result<String> {
        let endpoint = format!("repos/{{owner}}/{{repo}}/pulls/{number}/reviews");
        let body = serde_json::to_vec(review)?;
        let posted = self.json_with(&["api", "--method", "POST", &endpoint, "--input", "-"], Some(body))?;
        match text(&posted, "html_url") {
            url if url.is_empty() => bail!("GitHub took the review but gave no address for it"),
            url => Ok(url),
        }
    }
}

/// The last `max` lines of a log of `gh run view --log-failed`, without the
/// job name, the time and the colours that start every line.
pub(crate) fn log_tail(log: &str, max: usize) -> Vec<String> {
    let lines: Vec<String> = log
        .lines()
        .map(|line| {
            let message = line.splitn(3, '\t').last().unwrap_or(line);
            let message = match message.split_once(' ') {
                Some((time, rest)) if iso_secs(time) > 0 && time.ends_with('Z') => rest,
                _ => message,
            };
            without_colours(message.trim_start_matches('\u{feff}'))
        })
        .collect();
    let skip = lines.len().saturating_sub(max);
    lines.into_iter().skip(skip).collect()
}

/// `s` without terminal escape sequences.
fn without_colours(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            out.push(c);
        } else if chars.next() == Some('[') {
            // A sequence ends with a letter.
            chars.by_ref().find(char::is_ascii_alphabetic);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn checks_roll_up() {
        let of = |checks: Value| rollup(&json!({ "statusCheckRollup": checks }));
        assert_eq!(of(json!([])), Bucket::None);
        assert_eq!(
            of(json!([{ "status": "COMPLETED", "conclusion": "SKIPPED" }])),
            Bucket::None
        );
        assert_eq!(
            of(json!([{ "status": "COMPLETED", "conclusion": "SUCCESS" }, { "state": "SUCCESS" }])),
            Bucket::Pass
        );
        assert_eq!(
            of(json!([{ "status": "IN_PROGRESS", "conclusion": "" }, { "state": "SUCCESS" }])),
            Bucket::Pending
        );
        assert_eq!(
            of(json!([{ "status": "QUEUED" }, { "status": "COMPLETED", "conclusion": "FAILURE" }])),
            Bucket::Fail
        );
    }

    #[test]
    fn job_numbers_come_from_the_link() {
        let link = "https://github.com/o/r/actions/runs/123/job/456?pr=1";
        assert_eq!(number_after(link, "/job/").as_deref(), Some("456"));
        assert_eq!(number_after(link, "/runs/").as_deref(), Some("123"));
        assert_eq!(number_after("https://ci.example.com/x", "/job/"), None);
    }

    #[test]
    fn a_log_is_cut_to_its_end_and_cleaned() {
        let log =
            "test\tRun\t2026-01-01T00:00:00.1Z one\ntest\tRun\t2026-01-01T00:00:01.1Z \u{1b}[31mtwo failed\u{1b}[0m\n";
        assert_eq!(log_tail(log, 1), ["two failed"]);
        assert_eq!(log_tail("plain line\n", 5), ["plain line"]);
    }
}
