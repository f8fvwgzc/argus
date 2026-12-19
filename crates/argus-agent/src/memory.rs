//! What the agent remembers. *Past reviews*: the stored reviews, with their
//! findings and what the user did with them. *Episodes*: what was done in the
//! project, whichever model did it; a finished review becomes one. *Long
//! term*: facts in the repository's graph, the same ones the graph tools of
//! Codex keep.

use crate::git::Change;
use crate::review::{name_of, Finding, FindingState, Review};
use crate::session::stored_reviews;
use crate::text::{one_line, page, PAGE_BYTES};
use crate::tools::{is_no_answer, Answer, Args, Bench};
use crate::Host;
use anyhow::{bail, Result};
use argus_memory::{episode_lines, related_episodes, remember_episode, Episode};
use serde_json::{json, Value};
use std::path::Path;

/// Reviews one answer lists.
const MAX_REVIEWS: usize = 12;
/// Tokens of recalled facts in the first message, and in an answer.
const FIRST_BUDGET: usize = 800;
const ANSWER_BUDGET: usize = 2_000;
/// Files named in the question to the memory.
const MAX_FILES: usize = 20;
/// Related earlier work in the first message: how many, and in how many tokens.
const EPISODES: usize = 4;
const EPISODE_BUDGET: usize = 600;

/// A past finding and what became of it.
fn finding_line(f: &Finding) -> String {
    let outcome = match f.state {
        FindingState::Open => "left open".to_string(),
        FindingState::Accepted => "accepted by the user".to_string(),
        FindingState::Dismissed if f.reason.is_empty() => "dismissed".to_string(),
        FindingState::Dismissed => format!("dismissed: {}", one_line(&f.reason, 300)),
    };
    format!(
        "- {} {}: {} ({}:{}), {outcome}\n",
        name_of(f.severity),
        name_of(f.kind),
        one_line(&f.title, 200),
        f.file,
        f.line
    )
}

fn review_text(r: &Review) -> String {
    let verdict = r.verdict.map_or("no verdict", |v| v.words());
    let mut text = format!(
        "## {} {}: {} ({verdict})\n",
        argus_memory::date(r.created_at),
        r.project,
        one_line(&r.title, 200)
    );
    for f in &r.findings {
        text.push_str(&finding_line(f));
    }
    text
}

/// Finished reviews that have a finding in one of `files` and hold all of
/// `words`; every one when neither is given.
fn matching(reviews: Vec<Review>, own: &str, files: &[String], words: &str) -> Vec<Review> {
    let words: Vec<String> = words.split_whitespace().map(str::to_lowercase).collect();
    reviews
        .into_iter()
        .filter(|r| r.id != own && (r.verdict.is_some() || !r.findings.is_empty()))
        .filter(|r| files.is_empty() || r.findings.iter().any(|f| files.contains(&f.file)))
        .filter(|r| {
            let mut text = format!("{} {}", r.title, r.summary);
            for f in &r.findings {
                text.push_str(&format!(" {} {} {}", f.title, f.file, f.reason));
            }
            let text = text.to_lowercase();
            words.iter().all(|w| text.contains(w))
        })
        .take(MAX_REVIEWS)
        .collect()
}

pub(crate) fn past_reviews(bench: &Bench, args: &Args) -> Result<Answer> {
    let project = if args.flag("all_projects") {
        bench.other_projects()?;
        ""
    } else {
        &bench.project.id
    };
    let reviews = stored_reviews(bench.host.get(), project)?;
    let words = args.maybe_text("words").unwrap_or_default();
    let found = matching(reviews, &bench.review, &args.texts("files"), &words);
    if found.is_empty() {
        return Ok(Answer::plain("No earlier review matches."));
    }
    let body: String = found.iter().map(review_text).collect();
    let body = page(&body.lines().collect::<Vec<_>>(), 1, PAGE_BYTES).text;
    Ok(bench.data("earlier reviews", &body, "The code may have changed since."))
}

/// What the runtime tells the agent at the start of a review: earlier
/// findings in the changed files, work that has to do with them, and facts
/// about them. "" when there is nothing, or when the memory cannot answer.
pub(crate) fn first_notes(bench: &Bench, title: &str) -> String {
    let files: Vec<String> = bench.changes.iter().map(|c| c.path.clone()).collect();
    let mut text = String::new();
    let mut told = Vec::new();
    if let Ok(reviews) = stored_reviews(bench.host.get(), &bench.project.id) {
        for mut review in matching(reviews, &bench.review, &files, "").into_iter().take(5) {
            review.findings.retain(|f| files.contains(&f.file));
            text.push_str(&review_text(&review));
            told.push(review.id);
        }
    }
    let (store, project) = (bench.host.get().store(), &bench.project.id);
    let mut episodes = related_episodes(store, project, title, &files, &[], &bench.review, EPISODES);
    episodes.retain(|e| !told.contains(&e.of));
    let lines = episode_lines(&episodes, EPISODE_BUDGET);
    if !lines.is_empty() {
        text.push_str(&format!("## Related earlier work here\n{lines}"));
    }
    if let Some(root) = &bench.graph_root {
        let named: Vec<&str> = files.iter().take(MAX_FILES).map(String::as_str).collect();
        let query = format!("{title} {}", named.join(" "));
        let asked = json!({ "query": query, "budget": FIRST_BUDGET });
        if let Ok(facts) = bench.graph(root, "recall_memory", asked) {
            let facts = facts.trim();
            if !facts.is_empty() && !facts.starts_with("No stored fact") && !is_no_answer(facts) {
                text.push_str(&format!("## Facts noted about this project\n{facts}\n"));
            }
        }
    }
    text
}

/// Keep a finished review for later work of any model. `ms` is how long the
/// run took that gave the verdict.
pub(crate) fn remember(host: &dyn Host, review: &Review, changes: &[Change], ms: u64) {
    let Some(verdict) = review.verdict else { return };
    // Those with a finding first: of a long list the end is lost.
    let mut files: Vec<String> = Vec::new();
    let found = review.findings.iter().map(|f| &f.file);
    for file in found.chain(changes.iter().map(|c| &c.path)) {
        if !files.contains(file) {
            files.push(file.clone());
        }
    }
    let episode = Episode {
        project_id: review.project_id.clone(),
        of: review.id.clone(),
        title: review.title.clone(),
        work: "review".to_string(),
        model: host.providers().describe(&review.pick()).1,
        asked: review.title.clone(),
        // The verdict last: of a long answer the end is kept.
        answer: format!("{}\n\nVerdict: {}", review.summary, verdict.words()),
        files,
        contexts: Vec::new(),
        tokens: review.tokens.total(),
        ms,
        ok: true,
        // Not the end: a later verdict of this review takes the place of this one.
        at: review.created_at,
    };
    if remember_episode(host.store(), &episode).is_err() {
        eprintln!("argus: review {} could not be noted as earlier work", review.id);
    }
}

pub(crate) fn recall_tool(bench: &Bench, args: &Args) -> Result<Answer> {
    let query = args.text("query")?;
    let Some(root) = &bench.graph_root else {
        bail!("this repository has no graph yet, so it has no memory");
    };
    let asked = json!({ "query": query, "budget": ANSWER_BUDGET });
    let facts = bench.graph(root, "recall_memory", asked)?;
    if is_no_answer(&facts) {
        bail!("the memory of this repository cannot answer now; go on without it");
    }
    Ok(bench.data("memory", &facts, "Notes of earlier sessions: they may be out of date."))
}

pub(crate) fn retain_tool(bench: &Bench, args: &Args) -> Result<Answer> {
    let text = args.text("text")?;
    let kind = args.text("kind")?;
    match kind.as_str() {
        "world" | "experience" | "observation" => {}
        "convention" | "decision" if bench.asked_by_user => {}
        "convention" | "decision" => {
            bail!("conventions and decisions are the user's to make: note one only when the user said it in the chat")
        }
        _ => bail!("`kind` is world, experience, observation, convention or decision"),
    }
    let Some(root) = &bench.graph_root else {
        bail!("this repository has no graph yet, so nothing can be noted");
    };
    let key = args.maybe_text("key").unwrap_or_default();
    let ask = |tool: &str, args: Value| bench.graph(root, tool, args);
    Ok(Answer::plain(retain(&ask, &bench.review, &text, &kind, &key)?))
}

/// Asks the graph of one repository: a tool and its arguments.
type Ask<'a> = &'a dyn Fn(&str, Value) -> Result<String>;

/// Store one fact, with the review it came from, if it came from one. The
/// tag says so too: `retain_memory` did not always take a source. The graph is
/// asked first: while it is being indexed, another one would take the fact.
fn retain(ask: Ask, review: &str, text: &str, kind: &str, key: &str) -> Result<String> {
    let ready = ask("recall_memory", json!({ "query": one_line(text, 200), "budget": 100 }))?;
    if is_no_answer(&ready) {
        bail!("the memory of this repository cannot take a note now");
    }
    let (from, source) = match review {
        "" => ("chat", "chat".to_string()),
        id => ("review", format!("review:{id}")),
    };
    let fact = json!({
        "text": one_line(text, argus_memory::MAX_FACT_CHARS),
        "kind": kind,
        "key": key,
        "tags": [from, source],
        "source": source,
    });
    ask("retain_memory", fact)
}

/// The user dismissed a finding and said why: that is a convention of the
/// project, for every later review.
pub(crate) fn retain_dismissal(host: &dyn Host, root: &Path, review: &str, finding: &Finding) -> Result<String> {
    let text = format!(
        "In reviews, do not report \"{}\" in {}: {}",
        one_line(&finding.title, 300),
        finding.file,
        one_line(&finding.reason, 1200)
    );
    let ask = |tool: &str, args: Value| host.graph(root, tool, &args);
    retain(&ask, review, &text, "convention", "")
}
