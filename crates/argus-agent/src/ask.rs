//! One question to a model without a change under review: the loop of a review
//! with the tools that read a project. It is kept nowhere; whoever asks hears
//! it and keeps what it wants.

use crate::git::Repo;
use crate::input::{Form, Head};
use crate::llm::Client;
use crate::process::Cancel;
use crate::prompt::READING;
use crate::review::{Item, ItemKind, Private, Review, Scope, Target};
use crate::room;
use crate::runtime::{Halt, Run};
use crate::session::Session;
use crate::text::new_id;
use crate::tools::{best_root, definitions_without_change, Bench};
use crate::{settings, Host, HostRef};
use anyhow::{anyhow, Result};
use argus_providers::{Answer, ApiAsk, Heard, NoAnswer};
use std::collections::HashSet;
use std::sync::{mpsc, Arc};

/// The one version there is: the files as they are now, also what is not
/// committed. Empty where there is no commit. With the reason when only the
/// last commit can be shown.
fn as_it_is(repo: &Repo) -> (Scope, Option<String>) {
    let Ok((commit, branch)) = repo.head() else {
        return (Scope::default(), None);
    };
    let (now, why) = match repo.snapshot() {
        Ok(now) => (now, None),
        Err(e) => (None, Some(format!("{e:#}"))),
    };
    let (head, uncommitted) = now.unwrap_or_else(|| (commit.clone(), 0));
    let name = branch.unwrap_or_else(|| commit.clone());
    let scope = Scope {
        base: commit.clone(),
        head,
        head_commit: commit,
        merge_commit: None,
        base_name: name.clone(),
        head_name: name,
        uncommitted,
    };
    (scope, why)
}

/// A row of the talk in the words of the caller; `None` for what is said by
/// the result.
fn heard(item: Item) -> Option<Heard> {
    let id = item.seq.to_string();
    match item.kind {
        _ if item.kind != ItemKind::Tool && item.text.is_empty() => None,
        ItemKind::Assistant => Some(Heard::Text { id, text: item.text }),
        ItemKind::Reasoning => Some(Heard::Reasoning { id, text: item.text }),
        ItemKind::Tool => Some(Heard::Tool {
            id,
            name: item.tool.unwrap_or_default(),
            args: item.args.unwrap_or_default(),
            output: (!item.running).then(|| item.output.unwrap_or_default()),
            ms: (!item.running).then_some(item.ms.unsigned_abs()),
            ok: item.ok,
        }),
        _ => None,
    }
}

/// The start of a step that was heard of only when it had ended.
fn start_of(heard: &Heard) -> Option<(String, Heard)> {
    match heard {
        Heard::Tool { id, name, args, .. } => Some((
            id.clone(),
            Heard::Tool {
                id: id.clone(),
                name: name.clone(),
                args: args.clone(),
                output: None,
                ms: None,
                ok: true,
            },
        )),
        _ => None,
    }
}

pub(crate) fn ask(host: &dyn Host, ask: ApiAsk, hear: &mut dyn FnMut(Heard)) -> Result<Answer> {
    let project = host.projects().into_iter().find(|p| p.id == ask.project_id);
    let project = project.ok_or_else(|| anyhow!("there is no such project"))?;
    let provider = host.providers().api_for(&ask.pick)?;
    let cancel = Cancel::from(ask.cancel);
    let repo = Repo::new(&ask.root, cancel.clone());
    let host = host.shared().map_or(HostRef::Borrowed(host), HostRef::Shared);

    let id = new_id(&project.id);
    let target = Target::Worktree {
        path: ask.root.display().to_string(),
    };
    let review = Review::new(id.clone(), &project, &ask.pick, target, String::new(), host.get().now());
    let (scope, only_commit) = as_it_is(&repo);
    let (send, rows) = mpsc::channel();
    let session = Arc::new(Session::watched(review, Private::default(), send));
    let bench = Bench {
        graph_root: best_root(&project, Some(&ask.root), &host.get().graph_roots()),
        host: host.clone(),
        project: project.clone(),
        review: String::new(),
        scope,
        repo,
        changes: Vec::new(),
        pull: None,
        github: Err("there is no pull request here".to_string()),
        fence: id,
        page: room::page(provider.window),
        asked_by_user: true,
        cancel: cancel.clone(),
    };
    let mut run = Run {
        max_tokens: match provider.window {
            Some(_) => u64::MAX,
            None => settings::max_tokens(&host.get().data_dir()),
        },
        host,
        client: Arc::new(Client::new()),
        session,
        project,
        form: Form::of(&ask.pick),
        head: Head {
            model: ask.pick.model,
            effort: ask.pick.effort,
            summary: true,
            cache_key: ask.cache_key,
            instructions: ask.instructions + READING,
            tools: definitions_without_change(),
        },
        cancel,
        chat: true,
        question: true,
        input: Vec::new(),
        other_model: None,
        provider: provider.clone(),
    };
    let prompt = ask.prompt;
    let (end, tokens) = std::thread::scope(|scope| {
        // The rows end when the run is dropped, which is when it is over.
        let work = scope.spawn(move || {
            run.put(&prompt);
            if let Some(why) = only_commit {
                run.say(&format!(
                    "[Argus] The files that are not committed cannot be shown ({why}). read_file and \
                     search_code show the last commit: say so in your answer."
                ));
            }
            let end = run.work(bench);
            (end, run.session.review().tokens)
        });
        let mut begun = HashSet::new();
        for step in rows.into_iter().filter_map(heard) {
            if let Some((id, start)) = start_of(&step) {
                // Some steps are told only when they are over.
                if begun.insert(id) && step != start {
                    hear(start);
                }
            }
            hear(step);
        }
        work.join().map_err(|_| anyhow!("the agent failed unexpectedly"))
    })?;
    let why = match end {
        Ok(text) => return Ok(Answer { text, tokens }),
        Err(Halt::Stopped) => "stopped".to_string(),
        Err(Halt::Limit(why) | Halt::Failed(why)) => provider.key.redact(&why),
    };
    Err(NoAnswer { why, tokens }.into())
}
