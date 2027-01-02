//! The HTTP API of the Reviewer (desktop/DESIGN.md section 9).

use crate::git::Repo;
use crate::github::{Gh, GitHub, Pull};
use crate::input::{Form, Head};
use crate::llm::Client;
use crate::process::Cancel;
use crate::prompt::INSTRUCTIONS;
use crate::review::{Finding, FindingState, Item, ItemKind, Private, Review, RunState, Target};
use crate::runtime::{start, Run};
use crate::session::{lock, recover_all, stored_with_claims, Session};
use crate::text::{new_id, one_line};
use crate::tools::{best_root, definitions};
use crate::{memory, post, prepare, scope, settings, About, Call, Host, HostRef, Newest, ProjectInfo};
use anyhow::{anyhow, bail, Result};
use argus_memory::forget_episodes;
use argus_providers::{Ask, Route, Use, Work};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

/// Reviews that may run at the same time.
const MAX_RUNNING: usize = 4;
/// Reviews kept in memory; the others are read again when asked for.
const MAX_SESSIONS: usize = 32;
const MAX_MESSAGE: usize = 50_000;
/// Commits offered as a target.
const COMMITS: usize = 50;
/// How long the answer to "who is signed in" holds. A sign-in shows soon.
const SIGNED_IN: Duration = Duration::from_secs(300);
const SIGNED_OUT: Duration = Duration::from_secs(20);
/// How long a dismissal waits for the memory to take its reason.
const NOTE_WAIT: Duration = Duration::from_secs(2);

/// What is known of the GitHub CLI: when it was asked, where it is, who is signed in.
type Login = (Instant, PathBuf, Option<String>);

/// The Reviewer's state. One per daemon.
pub(crate) struct Api {
    client: Arc<Client>,
    sessions: Mutex<HashMap<String, Arc<Session>>>,
    /// Held while a run is started, so that the limit of running reviews holds.
    starting: Mutex<()>,
    /// True when the reviews the last daemon left running are marked.
    recovered: Mutex<bool>,
    login: Mutex<Option<Login>>,
}

/// What a run needs beside its review.
struct Ready {
    project: ProjectInfo,
    max_tokens: u64,
    pick: Use,
    provider: argus_providers::Api,
}

fn text_field<'a>(body: &'a Value, name: &str) -> Result<&'a str> {
    let text = body.get(name).and_then(Value::as_str).map(str::trim);
    text.filter(|t| !t.is_empty())
        .ok_or_else(|| anyhow!("`{name}` is missing"))
}

fn project(host: &dyn Host, id: &str) -> Result<ProjectInfo> {
    let found = host.projects().into_iter().find(|p| p.id == id);
    let project = found.ok_or_else(|| anyhow!("there is no such project"))?;
    if !project.git {
        bail!(
            "{} is not a git repository, so there is nothing to compare",
            project.name
        );
    }
    Ok(project)
}

/// Whether a review of `target` is one of `work`: of its pull request, of its
/// worktree, or of its branch compared with another.
pub(crate) fn is_about(target: &Target, work: &About) -> bool {
    let same_folder = |path: &str| {
        let path = Path::new(path);
        work.worktree.is_some_and(|folder| {
            path == folder || matches!((path.canonicalize(), folder.canonicalize()), (Ok(a), Ok(b)) if a == b)
        })
    };
    let branch = work.branch;
    match target {
        Target::Pr { number } => work.pull_request == Some(*number),
        Target::Worktree { path } => same_folder(path),
        Target::Branches { head, .. } => {
            !branch.is_empty()
                && (head == branch
                    || head.strip_prefix("origin/") == Some(branch)
                    || head.strip_prefix("refs/heads/") == Some(branch))
        }
        Target::Commits { .. } => false,
    }
}

impl Api {
    pub(crate) fn new() -> Api {
        Api {
            client: Arc::new(Client::new()),
            sessions: Mutex::new(HashMap::new()),
            starting: Mutex::new(()),
            recovered: Mutex::new(false),
            login: Mutex::new(None),
        }
    }

    pub(crate) fn handle(&self, host: &Arc<dyn Host>, call: &Call) -> Result<Value> {
        let path: Vec<&str> = call.path.split('/').collect();
        match (call.method, path.as_slice()) {
            ("GET", ["reviewer"]) => {
                let of = call.param("project").unwrap_or_default();
                return Ok(self.settings(host.as_ref(), &of));
            }
            ("POST", ["reviewer"]) => {
                call.only_local()?;
                settings::update(&host.data_dir(), call.body)?;
                return Ok(self.settings(host.as_ref(), ""));
            }
            ("GET", ["reviewer", "targets"]) => {
                let id = call.param("project").unwrap_or_default();
                return targets(host.as_ref(), &project(host.as_ref(), &id)?);
            }
            _ => {}
        }
        self.recover(host.as_ref())?;
        match (call.method, path.as_slice()) {
            ("GET", ["reviews"]) => {
                let of = call.param("project").unwrap_or_default();
                let (reviews, claims) = stored_with_claims(host.as_ref(), &of)?;
                Ok(json!({ "reviews": reviews, "claim_totals": claims }))
            }
            ("POST", ["reviews"]) => {
                call.only_local()?;
                self.create(host, call.body)
            }
            ("GET", ["reviews", id]) => {
                let session = self.session(host.as_ref(), id)?;
                let after = match call.param("after") {
                    Some(n) => Some(n.parse().map_err(|_| anyhow!("`after` must be a number"))?),
                    None => None,
                };
                // The rows first: a run that ends between the two is seen as
                // still running, and the caller asks again.
                let items = session.rows(after);
                Ok(json!({ "review": session.review(), "items": items, "claim_totals": session.tally() }))
            }
            ("DELETE", ["reviews", id]) => {
                call.only_local()?;
                let session = self.session(host.as_ref(), id)?;
                session.stop();
                forget_episodes(host.store(), &session.review().project_id, id)?;
                session.delete(host.as_ref())?;
                lock(&self.sessions).remove(*id);
                Ok(json!({ "deleted": true }))
            }
            ("POST", ["reviews", id, "message"]) => {
                call.only_local()?;
                let session = self.session(host.as_ref(), id)?;
                self.message(host, &session, text_field(call.body, "text")?)
            }
            ("POST", ["reviews", id, "stop"]) => {
                let session = self.session(host.as_ref(), id)?;
                session.stop();
                Ok(json!(session.review()))
            }
            ("POST", ["reviews", id, "findings", finding]) => {
                call.only_local()?;
                let session = self.session(host.as_ref(), id)?;
                judge(host, &session, finding, call.body)
            }
            ("GET", ["reviews", id, "github"]) => {
                let session = self.session(host.as_ref(), id)?;
                Ok(draft(host.as_ref(), &session)?.0.json())
            }
            ("POST", ["reviews", id, "github"]) => {
                call.only_local()?;
                let session = self.session(host.as_ref(), id)?;
                publish(host.as_ref(), &session, post::event(call.body)?)
            }
            _ => bail!("no such endpoint"),
        }
    }

    /// Once per daemon, before the first review is read or started.
    fn recover(&self, host: &dyn Host) -> Result<()> {
        let mut recovered = lock(&self.recovered);
        if !*recovered {
            recover_all(host)?;
            *recovered = true;
        }
        Ok(())
    }

    /// The newest stored review of `project` that is about `work`.
    pub(crate) fn newest(&self, host: &dyn Host, project: &str, work: &About) -> Option<Newest> {
        // Else a review that the last daemon left running would still say so.
        let _ = self.recover(host);
        let (reviews, _) = stored_with_claims(host, project).ok()?;
        let stored = reviews.into_iter().find(|review| is_about(&review.target, work))?;
        // One that runs here knows more than was written of it yet.
        let live = lock(&self.sessions).get(&stored.id).map(|session| session.review());
        let review = live.unwrap_or(stored);
        let open = |f: &&Finding| f.state != FindingState::Dismissed;
        Some(Newest {
            findings: review.findings.iter().filter(open).count(),
            state: match review.state {
                RunState::Running => "running",
                RunState::Idle => "idle",
                RunState::Failed => "failed",
                RunState::Stopped => "stopped",
            },
            made_at: review.created_at,
            id: review.id,
        })
    }

    fn session(&self, host: &dyn Host, id: &str) -> Result<Arc<Session>> {
        if let Some(session) = lock(&self.sessions).get(id) {
            session.touch();
            return Ok(session.clone());
        }
        let known = id.len() == 16 && id.chars().all(|c| c.is_ascii_hexdigit());
        let loaded = if known { Session::load(host, id)? } else { None };
        let loaded = loaded.ok_or_else(|| anyhow!("there is no such review"))?;
        Ok(self.remember(loaded))
    }

    /// Keep a session, unless another call was faster: there must be one only.
    fn remember(&self, session: Session) -> Arc<Session> {
        let mut sessions = lock(&self.sessions);
        if sessions.len() >= MAX_SESSIONS {
            // One that another call still holds must stay the only one too.
            let unused = sessions
                .values()
                .filter(|s| Arc::strong_count(s) == 1 && !s.is_running())
                .min_by_key(|s| s.last_used())
                .map(|s| s.id.clone());
            if let Some(id) = unused {
                sessions.remove(&id);
            }
        }
        sessions
            .entry(session.id.clone())
            .or_insert_with(|| Arc::new(session))
            .clone()
    }

    /// The settings, and the model of a review in `project`. An id that no
    /// project has says as little as none.
    fn settings(&self, host: &dyn Host, project: &str) -> Value {
        let dir = host.data_dir();
        let known = host.projects().iter().any(|p| p.id == project);
        let gh = host.gh();
        let login = gh.as_deref().and_then(|program| self.login(program, &dir));
        json!({
            "route": route(host, if known { project } else { "" }, None),
            "max_tokens": settings::max_tokens(&dir),
            "gh": { "path": gh, "login": login },
        })
    }

    fn login(&self, program: &Path, folder: &Path) -> Option<String> {
        if let Some((at, path, login)) = lock(&self.login).as_ref() {
            let holds = if login.is_some() { SIGNED_IN } else { SIGNED_OUT };
            if path == program && at.elapsed() < holds {
                return login.clone();
            }
        }
        // Asked without the lock: it goes over the network.
        let login = Gh::new(program, folder, Cancel::default()).login();
        *lock(&self.login) = Some((Instant::now(), program.to_path_buf(), login.clone()));
        login
    }

    /// What a run needs, with the model `own` when one was chosen; an error
    /// says what the user has to set first.
    fn ready(&self, host: &dyn Host, project_id: &str, own: Option<&Use>) -> Result<Ready> {
        let project = project(host, project_id)?;
        let pick = route(host, project_id, own).usable()?;
        let running = lock(&self.sessions).values().filter(|s| s.is_running()).count();
        if running >= MAX_RUNNING {
            bail!("{MAX_RUNNING} reviews are running; stop one or wait until one is done");
        }
        let provider = host.providers().api_for(&pick)?;
        Ok(Ready {
            project,
            max_tokens: match provider.window {
                Some(_) => u64::MAX,
                None => settings::max_tokens(&host.data_dir()),
            },
            provider,
            pick,
        })
    }

    /// `POST reviews`.
    fn create(&self, host: &Arc<dyn Host>, body: &Value) -> Result<Value> {
        let target: Target = serde_json::from_value(body.get("target").cloned().unwrap_or(Value::Null))
            .map_err(|_| anyhow!("`target` must be a pull request, two branches, two commits or a worktree"))?;
        let note = body.get("note").and_then(Value::as_str).unwrap_or("").trim();
        if note.len() > MAX_MESSAGE {
            bail!("the note is too long");
        }
        let own = Use::read(body.get("use").unwrap_or(&Value::Null))?;
        let _starting = lock(&self.starting);
        let ready = self.ready(host.as_ref(), text_field(body, "project_id")?, own.as_ref())?;
        let title = scope::precheck(&ready.project, &target)?;
        let id = new_id(&ready.project.id);
        let review = Review::new(id, &ready.project, &ready.pick, target, title, host.now());
        let private = Private {
            own,
            note: note.to_string(),
            ..Private::default()
        };
        let session = self.remember(Session::new(review, private));
        if !note.is_empty() {
            session.add(host.as_ref(), Item::new(ItemKind::User, note));
        }
        Ok(json!(self.run(host, &session, ready, false)))
    }

    /// `POST reviews/<id>/message`. While the agent works, the message joins
    /// its next step.
    fn message(&self, host: &Arc<dyn Host>, session: &Arc<Session>, text: &str) -> Result<Value> {
        if text.len() > MAX_MESSAGE {
            bail!("the message is too long");
        }
        let _starting = lock(&self.starting);
        let ready = || {
            let (project_id, began, own) = session.with_state(|s| {
                (
                    s.review.project_id.clone(),
                    s.private.began.clone(),
                    s.private.own.clone(),
                )
            });
            if let Some(why) = began
                .as_ref()
                .and_then(|b| route(host.as_ref(), &project_id, Some(b)).error)
            {
                bail!("{why} This review stays with the model it began with: for another model, start a new review.");
            }
            self.ready(host.as_ref(), &project_id, began.or(own).as_ref())
        };
        let mut first = match session.is_running() {
            true => None,
            false => Some(ready()?),
        };
        session.add(host.as_ref(), Item::new(ItemKind::User, text));
        let running = session.with_state(|s| {
            s.pending.push(text.to_string());
            s.review.state == RunState::Running
        });
        if !running {
            let ready = match first.take() {
                Some(ready) => ready,
                // The run ended between the two looks.
                None => ready()?,
            };
            self.run(host, session, ready, true);
        }
        Ok(json!(session.review()))
    }

    /// Set the review to running and start the agent. `starting` is held.
    fn run(&self, host: &Arc<dyn Host>, session: &Arc<Session>, ready: Ready, chat: bool) -> Review {
        let cancel = Cancel::default();
        let review = session.change(host.as_ref(), |s| {
            s.review.state = RunState::Running;
            s.review.error = None;
            s.cancel = Some(cancel.clone());
            s.review.provider = ready.pick.provider;
            s.review.model = ready.pick.model.clone();
            s.review.effort = ready.pick.effort.clone();
            s.review.clone()
        });
        start(Run {
            host: HostRef::Shared(host.clone()),
            client: self.client.clone(),
            session: session.clone(),
            form: Form::of(&ready.pick),
            provider: ready.provider,
            head: Head {
                model: ready.pick.model,
                effort: ready.pick.effort,
                summary: true,
                cache_key: format!("argus-review-{}", ready.project.id),
                instructions: INSTRUCTIONS.to_string(),
                tools: definitions(),
            },
            project: ready.project,
            max_tokens: ready.max_tokens,
            cancel,
            chat,
            question: false,
            input: Vec::new(),
            other_model: None,
        });
        review
    }
}

/// Which model reviews a change of the project (empty: of any), and why.
fn route(host: &dyn Host, project_id: &str, own: Option<&Use>) -> Route {
    host.providers().route(&Ask {
        work: Work::Review,
        project: project_id,
        repository: "",
        contexts: &[],
        status: None,
        own,
        name: &|id| host.projects().into_iter().find(|p| p.id == id).map(|p| p.name),
    })
}

/// `GET reviewer/targets`: what can be reviewed. Without GitHub the rest is
/// there, and `error` says why there are no pull requests.
fn targets(host: &dyn Host, project: &ProjectInfo) -> Result<Value> {
    let cancel = Cancel::default();
    let github = prepare::github(host, &project.root, cancel.clone());
    let repo = Repo::new(&project.root, cancel);
    let (pulls, branches, commits) = std::thread::scope(|scope| {
        let pulls = scope.spawn(|| match &github {
            Ok(github) => github.pulls().map_err(|e| format!("{e:#}")),
            Err(why) => Err(why.clone()),
        });
        let branches = repo.branches();
        let commits = repo.head().and_then(|(sha, _)| repo.log(&sha, None, COMMITS));
        let pulls = pulls.join().unwrap_or_else(|_| Err("gh could not be run".to_string()));
        (pulls, branches, commits)
    });
    let (pulls, error) = match pulls {
        Ok(pulls) => (pulls, None),
        Err(why) => (Vec::new(), Some(why)),
    };
    // A repository without a commit has no branch and no log.
    let commits: Vec<Value> = commits
        .unwrap_or_default()
        .iter()
        .map(|c| json!({ "sha": c.sha, "subject": c.subject, "at": c.at }))
        .collect();
    Ok(json!({
        "prs": pulls.iter().map(pull_json).collect::<Vec<_>>(),
        "branches": branches?,
        "default_branch": project.default_branch.as_ref().map(|(name, _)| name),
        "commits": commits,
        "error": error,
    }))
}

fn pull_json(pull: &Pull) -> Value {
    json!({
        "number": pull.number,
        "title": pull.title,
        "author": pull.author,
        "base": pull.base,
        "head": pull.head,
        "url": pull.url,
        "draft": pull.draft,
        "updated_at": pull.updated_at,
        "checks": pull.checks.name(),
    })
}

/// `POST reviews/<id>/findings/<fid>`. A dismissal with a reason is noted as a
/// convention of the project, and the agent hears of it with the next message.
fn judge(host: &Arc<dyn Host>, session: &Session, id: &str, body: &Value) -> Result<Value> {
    let state: FindingState = serde_json::from_value(body.get("state").cloned().unwrap_or(Value::Null))
        .map_err(|_| anyhow!("`state` must be open, accepted or dismissed"))?;
    let reason = body.get("reason").and_then(Value::as_str).unwrap_or("");
    let reason = match state {
        FindingState::Dismissed => one_line(reason, 2000),
        _ => String::new(),
    };
    let changed = session.change(host.as_ref(), |s| {
        let finding = s.review.findings.iter_mut().find(|f| f.id == id)?;
        let same = finding.state == state && finding.reason == reason;
        finding.state = state;
        finding.reason = reason.clone();
        let finding = finding.clone();
        if !same {
            let word = match state {
                FindingState::Open => "opened again",
                FindingState::Accepted => "accepted",
                FindingState::Dismissed => "dismissed",
            };
            let why = if reason.is_empty() {
                String::new()
            } else {
                format!(": {reason}")
            };
            s.private.news.push(format!("[Argus] The user {word} {id}{why}"));
        }
        Some((finding, same))
    });
    let (finding, same) = changed.ok_or_else(|| anyhow!("there is no such finding"))?;
    if state == FindingState::Dismissed && !reason.is_empty() && !same {
        note_dismissal(host, session, finding);
    }
    Ok(json!(session.review()))
}

/// Note the reason of a dismissal in the long-term memory. Without a graph
/// there is none; `past_reviews` still has the reason then. A graph that is
/// busy or being indexed answers late: the caller does not wait for that.
fn note_dismissal(host: &Arc<dyn Host>, session: &Session, finding: Finding) {
    let project_id = session.review().project_id;
    let project = host.projects().into_iter().find(|p| p.id == project_id);
    let Some(root) = project.and_then(|p| best_root(&p, None, &host.graph_roots())) else {
        return;
    };
    let (send, done) = mpsc::channel();
    let (host, review) = (host.clone(), session.id.clone());
    std::thread::spawn(move || {
        if memory::retain_dismissal(host.as_ref(), &root, &review, &finding).is_err() {
            eprintln!("argus: a reason of review {review} could not be noted in the memory");
        }
        let _ = send.send(());
    });
    let _ = done.recv_timeout(NOTE_WAIT);
}

/// The text for GitHub, the commit it is about, and the folder of the project.
fn draft(host: &dyn Host, session: &Session) -> Result<(post::Draft, String, PathBuf)> {
    let (review, scope) = session.with_state(|s| (s.review.clone(), s.private.scope.clone()));
    if review.state == RunState::Running {
        bail!("the agent is still working on this review");
    }
    let root = project(host, &review.project_id)?.root;
    let draft = post::draft(&root, &review, &scope)?;
    Ok((draft, scope.head, root))
}

/// `POST reviews/<id>/github`: the one place that writes to GitHub.
fn publish(host: &dyn Host, session: &Session, event: &'static str) -> Result<Value> {
    let (draft, commit, root) = draft(host, session)?;
    let github = prepare::github(host, &root, Cancel::default()).map_err(|why| anyhow!("{why}"))?;
    let payload = draft.payload(event, &commit);
    let print = argus_core::stable_id(&[&payload.to_string()]);
    // Set before it is sent, so that a second click does not post it twice.
    let before = session.with_state(|s| std::mem::replace(&mut s.private.posted, print.clone()));
    if before == print {
        bail!("this review is already on GitHub");
    }
    match github.post_review(draft.number, &payload) {
        Ok(url) => {
            session.change(host, |s| s.review.posted_url = Some(url.clone()));
            Ok(json!({ "url": url }))
        }
        Err(e) => {
            session.with_state(|s| s.private.posted = before);
            Err(e)
        }
    }
}
