//! What a run starts from: the two versions, the changed files, and the first
//! message.

use crate::git::Repo;
use crate::github::{Gh, GitHub};
use crate::memory::first_notes;
use crate::process::Cancel;
use crate::prompt::{first_message, First};
use crate::review::{Scope, Stage, Target};
use crate::runtime::Run;
use crate::tools::{best_root, pull_text, Bench};
use crate::{repeats, room, scope, Host, ProjectInfo};
use anyhow::{anyhow, bail, Result};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// GitHub for a project, or why it cannot be asked.
pub(crate) fn github(host: &dyn Host, root: &Path, cancel: Cancel) -> Result<Arc<dyn GitHub>, String> {
    match host.gh() {
        Some(program) => Ok(Arc::new(Gh::new(&program, root, cancel))),
        None => Err("the GitHub CLI (gh) is not installed".to_string()),
    }
}

/// The folder git reads in: the worktree under review while it exists, else
/// the project's main checkout, which shares its objects.
fn folder(project: &ProjectInfo, target: &Target) -> PathBuf {
    match target {
        Target::Worktree { path } => scope::worktree(project, path).unwrap_or_else(|_| project.root.clone()),
        _ => project.root.clone(),
    }
}

fn bench<'a>(run: &Run<'a>, scope: Scope, target: &Target, fence: String) -> Result<Bench<'a>> {
    let root = folder(&run.project, target);
    let repo = Repo::new(&root, run.cancel.clone());
    let changes = repo.changes(&scope.base, &scope.head)?;
    Ok(Bench {
        graph_root: best_root(&run.project, Some(&root), &run.host.get().graph_roots()),
        github: github(run.host.get(), &root, run.cancel.clone()),
        host: run.host.clone(),
        project: run.project.clone(),
        review: run.session.id.clone(),
        repo,
        scope,
        changes,
        pull: match target {
            Target::Pr { number } => Some(*number),
            _ => None,
        },
        fence,
        page: room::page(run.provider.window),
        asked_by_user: false,
        cancel: run.cancel.clone(),
    })
}

/// Resolve the target, note what it is in the review, and write the first
/// message.
pub(crate) fn first<'a>(run: &Run<'a>) -> Result<(Bench<'a>, String)> {
    let host = run.host.get();
    let target = run.session.review().target;
    let root = folder(&run.project, &target);
    let repo = Repo::new(&root, run.cancel.clone());
    let (resolved, pull) = match &target {
        Target::Pr { number } => {
            let github = github(host, &root, run.cancel.clone()).map_err(|why| anyhow!("{why}"))?;
            let (resolved, pull) = scope::of_pull(&repo, github.as_ref(), *number)?;
            (resolved, Some(pull))
        }
        _ => (scope::local(&repo, &run.project, &target)?, None),
    };
    let fence = crate::text::new_id(&run.session.id);
    let mut bench = bench(run, resolved.scope, &target, fence)?;
    if bench.changes.is_empty() {
        bail!("there is nothing to review: the two versions hold the same files");
    }
    bench.asked_by_user = run.chat;
    let stage = Stage {
        checks: pull.as_ref().map_or("none", |p| p.checks.name()).to_string(),
        merged: resolved.merged,
        deployed: None,
    };
    let note = run.session.change(host, |s| {
        s.review.title = resolved.title.clone();
        s.review.base = bench.scope.base.clone();
        s.review.head = bench.scope.head_commit.clone();
        s.review.files = bench.changes.len();
        s.review.additions = bench.changes.iter().map(|c| c.additions).sum();
        s.review.deletions = bench.changes.iter().map(|c| c.deletions).sum();
        s.review.stage = stage.clone();
        s.private.scope = bench.scope.clone();
        s.private.fence = bench.fence.clone();
        s.private.note.clone()
    });
    let memory = first_notes(&bench, &resolved.title);
    let candidates = repeats::candidates(&bench);
    let message = first_message(
        &bench,
        &First {
            title: &resolved.title,
            stage: &stage,
            pull: pull.as_ref().map(pull_text),
            note: &note,
            memory: &memory,
            candidates: &candidates,
        },
    )?;
    run.cancel.check()?;
    Ok((bench, message))
}

/// The same versions again, for a conversation that goes on.
pub(crate) fn again<'a>(run: &Run<'a>) -> Result<Bench<'a>> {
    let target = run.session.review().target;
    let (scope, fence) = run
        .session
        .with_state(|s| (s.private.scope.clone(), s.private.fence.clone()));
    if let Target::Pr { number } = target {
        // git may have thrown away commits that no branch holds.
        let repo = Repo::new(&run.project.root, run.cancel.clone());
        if !repo.has_commit(&scope.head) {
            let _ = repo.fetch(&format!("pull/{number}/head"));
        }
    }
    let mut bench = bench(run, scope, &target, fence)
        .map_err(|e| anyhow!("the versions of this review cannot be read any more ({e:#}); start a new review"))?;
    bench.asked_by_user = run.chat;
    Ok(bench)
}
