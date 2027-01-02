//! The daemon's Projects API (desktop/DESIGN.md section 4): Codex sessions
//! grouped by repository, their worktrees, branches, commits, traces and a
//! work review, for the desktop app.
//!
//! Sources, all read-only: the Codex home (`~/.codex`: rollout files under
//! `sessions/` and `archived_sessions/`, `session_index.jsonl`,
//! `config.toml`, whitelisted keys of `.codex-global-state.json`, and whether
//! somebody holds `thread-writer-locks/<id>.lock`, which is never locked), and
//! `git` run with `GIT_OPTIONAL_LOCKS=0`. There is no database here: rollout
//! files are read incrementally and kept in memory by thread id, the project
//! list is rebuilt at most every 5 seconds. Paths, prompts and diffs are only
//! returned to the caller; nothing is logged.
//!
//! The projects the user made or named are the one thing that is stored: the
//! daemon keeps them and hands them in with each call ([`Shelf`]). A made
//! project is listed without a Codex home too. Each project lists its
//! services, the folders a monorepo is made of ([`services`]).
//!
//! [`Projects::get`] answers `GET <prefix><path>` for every path
//! [`Projects::handles`] accepts. [`Projects::act`] changes a repository: it
//! commits, pushes or creates a pull request, when the user clicks.
//! [`Projects::change`] makes, names and forgets a project, which changes
//! only its stored record. [`usage_series`] builds `usage/series` from the
//! usage records the daemon passes in.

mod actions;
pub mod after;
mod agents;
pub mod bundle;
pub mod checkout;
mod codex;
pub mod commit;
mod git;
pub mod hands;
pub mod lane;
pub mod live;
mod lock;
mod place;
mod projects;
pub mod publish;
pub mod quiet;
mod review;
mod rollout;
mod series;
pub mod services;
mod sessions;
pub mod setup;
mod standing;
mod stored;
mod util;

pub use codex::{
    compact_limit, has_own_settings, model_reviews, own_model, own_model_provider, project_starts_graph_tools,
    provider_key, starts_graph_tools, trusted_by, trusts, COMPACT_LIMIT,
};
pub use commit::inside;
pub use lock::writer_locked;
pub use series::usage_series;
pub use services::Service;
pub use sessions::client_of;
pub use standing::{standing, Standing};
pub use stored::{NoShelf, Shelf, Stored, NAME_MAX, SERVICE_NAME_MAX};
pub use util::one_line;

use actions::{Hands, Step};
use anyhow::{anyhow, bail, Result};
use argus_core::programs::find_program;
use argus_core::terminal;
pub use git::normalize_remote;
use place::{Place, CHANGED};
use projects::{Project, Resolved, Snapshot};
use rollout::{feed, Trace};
use serde_json::{json, Value};
use sessions::{Session, SessionScan};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use util::{now_ms, par_map, percent_decode, query};

/// How long a project list is reused.
const SNAPSHOT_TTL: Duration = Duration::from_secs(5);
/// How long a folder's repository is remembered.
const RESOLVE_TTL: Duration = Duration::from_secs(60);
/// How long a prepared review is reused (its diffs read the same snapshot).
const REVIEW_TTL: Duration = Duration::from_secs(5);
/// Traces kept in memory.
const TRACES_KEPT: usize = 64;
/// Events a trace answer carries at most.
const MAX_EVENTS: usize = 2000;
/// Sessions `live` lists at most, and how long a finished one stays.
const LIVE_MAX: usize = 50;
const LIVE_FINISHED_MS: i64 = 10 * 60_000;
/// A stalled session (an open turn nobody writes, e.g. a crashed run) stays
/// in `live` for this long after its last line, not forever.
const LIVE_STALLED_MS: i64 = 24 * 3_600_000;
/// Commits `projects/<id>/commits` lists by default and at most.
const COMMITS_DEFAULT: usize = 300;
const COMMITS_MAX: usize = 5000;
/// Sessions `GET sessions` answers with, unless `limit` asks for fewer.
const SESSIONS_MAX: usize = 500;
/// Changed files a worktree lists by name.
const CHANGED_FILES: usize = 50;

/// A graph the daemon keeps for a folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Graph {
    pub root: PathBuf,
    pub files: i64,
    pub symbols: i64,
}

/// What the daemon passes with each call.
pub struct Context<'a> {
    /// The Codex home; without one there are no sessions, and the projects
    /// are those the user made and those Argus has a graph of.
    pub codex_home: Option<&'a Path>,
    /// The graphs the daemon keeps, asked for only when a project list is built.
    pub graphs: &'a (dyn Fn() -> Vec<Graph> + Sync),
    /// The projects the user made or named, read when a project list is built.
    pub stored: &'a dyn Shelf,
}

/// The home that is read when there is none: a folder that cannot exist, so
/// every read of it finds nothing.
const NO_HOME: &str = "/nonexistent/argus/no-codex-home";

/// The Codex home of `ctx`, or the one that holds nothing.
fn home_of<'a>(ctx: &Context<'a>) -> &'a Path {
    ctx.codex_home.unwrap_or(Path::new(NO_HOME))
}

/// What other features of the daemon need to know of a project.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectInfo {
    pub id: String,
    pub name: String,
    /// Its main checkout, or its folder outside git.
    pub root: PathBuf,
    /// A git repository whose folder exists.
    pub git: bool,
    /// (branch, ref to compare with), e.g. (`main`, `origin/main`).
    pub default_branch: Option<(String, String)>,
    /// Every checkout that exists, the main one first.
    pub worktrees: Vec<PathBuf>,
}

/// One API call, as a feature's crate gets it from the daemon.
#[derive(Debug, Clone, Copy)]
pub struct Call<'a> {
    /// `GET`, `POST` or `DELETE`.
    pub method: &'a str,
    /// The path after `/argus/api/`.
    pub path: &'a str,
    pub query: &'a str,
    /// The JSON body, `Null` without one.
    pub body: &'a Value,
    /// The caller is on this machine.
    pub local: bool,
}

impl Call<'_> {
    /// The value of the query parameter `key`, decoded.
    pub fn param(&self, key: &str) -> Option<String> {
        query(self.query, key)
    }

    /// Refuse a caller on another machine.
    pub fn only_local(&self) -> Result<()> {
        if !self.local {
            bail!("this is only possible on the machine Argus runs on");
        }
        Ok(())
    }
}

/// A trace being followed.
struct TraceEntry {
    path: PathBuf,
    size: u64,
    mtime: i64,
    offset: u64,
    trace: Trace,
    used: Instant,
}

/// Reviews by (project id, worktree), with when each was prepared.
type Reviews = HashMap<(String, String), (Instant, Arc<review::Review>)>;

/// The Projects API with its caches. One per daemon.
#[derive(Default)]
pub struct Projects {
    scan: Mutex<SessionScan>,
    snapshot: Mutex<Option<Arc<Snapshot>>>,
    resolved: Mutex<HashMap<String, (Instant, Resolved)>>,
    traces: Mutex<HashMap<String, TraceEntry>>,
    reviews: Mutex<Reviews>,
    /// Worktrees that a commit, a push or a pull request is under way in.
    taken: Mutex<HashSet<PathBuf>>,
    /// Held while a stored project is changed.
    changing: Mutex<()>,
}

/// The right to change a worktree, for one at a time.
struct Taken<'a> {
    all: &'a Mutex<HashSet<PathBuf>>,
    dir: &'a Path,
}

impl<'a> Taken<'a> {
    fn take(all: &'a Mutex<HashSet<PathBuf>>, dir: &'a Path) -> Option<Taken<'a>> {
        let free = lock(all).insert(dir.to_path_buf());
        // Made only when it is given out: dropping one gives the worktree back.
        free.then(|| Taken { all, dir })
    }
}

impl Drop for Taken<'_> {
    fn drop(&mut self) {
        lock(self.all).remove(self.dir);
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// The id segment after `prefix` in `path`, percent-decoded; it must be one
/// segment.
fn segment(rest: &str) -> Option<String> {
    let id = percent_decode(rest);
    (!id.is_empty() && !id.contains(['/', '\\'])).then_some(id)
}

/// A route of this API.
enum Route {
    List,
    Look,
    Detail(String),
    Commits(String),
    Git(String),
    Review(String),
    Diff(String),
    Trace(String),
    Sessions,
    Live,
}

fn route(path: &str) -> Option<Route> {
    let path = path.trim_end_matches('/');
    if path == "projects" {
        return Some(Route::List);
    }
    // No id looks like this.
    if path == "projects/look" {
        return Some(Route::Look);
    }
    if path == "live" {
        return Some(Route::Live);
    }
    if path == "sessions" {
        return Some(Route::Sessions);
    }
    if let Some(rest) = path.strip_prefix("sessions/") {
        return segment(rest.strip_suffix("/trace")?).map(Route::Trace);
    }
    let rest = path.strip_prefix("projects/")?;
    let (id, tail) = rest.split_once('/').unwrap_or((rest, ""));
    let id = segment(id)?;
    match tail {
        "" => Some(Route::Detail(id)),
        "commits" => Some(Route::Commits(id)),
        "git" => Some(Route::Git(id)),
        "review" => Some(Route::Review(id)),
        "review/diff" => Some(Route::Diff(id)),
        _ => None,
    }
}

impl Projects {
    pub fn new() -> Projects {
        Projects::default()
    }

    /// True when `path` (the API path after its prefix) is one of this API's
    /// GET endpoints.
    pub fn handles(path: &str) -> bool {
        route(path).is_some()
    }

    /// True when `path` also takes a `POST`, for [`Projects::act`].
    pub fn acts(path: &str) -> bool {
        matches!(route(path), Some(Route::Git(_)))
    }

    /// Answer `GET <path>?<query>`. An unknown project or session, or a
    /// worktree or file that is not the project's, is an error (the daemon
    /// answers 400).
    pub fn get(&self, ctx: &Context, path: &str, query_string: &str) -> Result<Value> {
        let route = route(path).ok_or_else(|| anyhow!("no such endpoint"))?;
        let q = |key: &str| query(query_string, key);
        let home = home_of(ctx);
        match route {
            Route::List => Ok(self.list(home, ctx)),
            Route::Look => self.look(ctx, q("root")),
            Route::Detail(id) => {
                let background = q("background").is_some_and(|v| v != "0" && v != "false");
                self.detail(home, ctx, &id, background)
            }
            Route::Commits(id) => {
                let limit = q("limit")
                    .and_then(|l| l.parse::<usize>().ok())
                    .unwrap_or(COMMITS_DEFAULT)
                    .clamp(1, COMMITS_MAX);
                self.commits(home, ctx, &id, limit)
            }
            Route::Git(id) => {
                let wt = q("worktree").ok_or_else(|| anyhow!("`worktree` is required"))?;
                let ask = q("pr").is_some_and(|v| v != "0" && v != "false");
                let (_, snap, dir) = self.worktree(home, ctx, &id, &wt)?;
                let default = snap.project(&id).and_then(|p| p.default.as_ref());
                Ok(actions::state(&dir, default, find_program("gh").as_deref(), ask))
            }
            Route::Review(id) => {
                let wt = q("worktree").ok_or_else(|| anyhow!("`worktree` is required"))?;
                Ok(self.review(home, ctx, &id, &wt)?.json())
            }
            Route::Diff(id) => {
                let wt = q("worktree").ok_or_else(|| anyhow!("`worktree` is required"))?;
                let file = q("path").ok_or_else(|| anyhow!("`path` is required"))?;
                let review = self.review(home, ctx, &id, &wt)?;
                let row = review
                    .file(&file)
                    .ok_or_else(|| anyhow!("`path` is not one of the review's files"))?;
                review::diff(Path::new(&review.worktree), &review, row)
            }
            Route::Trace(id) => {
                let after = q("after").and_then(|a| a.parse::<i64>().ok());
                self.trace(home, &id, after)
            }
            Route::Live => Ok(self.live(home, ctx)),
            Route::Sessions => {
                let limit = q("limit").and_then(|l| l.parse().ok()).unwrap_or(SESSIONS_MAX);
                Ok(self.all_sessions(home, ctx, limit.clamp(1, SESSIONS_MAX)))
            }
        }
    }

    /// Answer `POST projects/<id>/git`: commit, push or create a pull request in
    /// the user's own repository, as they clicked it. `busy` says who works in a
    /// worktree, of those that cannot be seen from here.
    pub fn act(&self, ctx: &Context, call: &Call, busy: &dyn Fn(&Path) -> Option<String>) -> Result<Value> {
        call.only_local()?;
        let Some(Route::Git(id)) = route(call.path) else {
            bail!("no such project");
        };
        let home = home_of(ctx);
        let step = Step::of(call.body)?;
        let wt = call.body.get("worktree").and_then(Value::as_str);
        let wt = wt.ok_or_else(|| anyhow!("`worktree` is required"))?;
        let (sessions, snap, dir) = self.worktree(home, ctx, &id, wt)?;
        let project = snap.project(&id).ok_or_else(|| anyhow!("no such project: {id}"))?;
        let Some(_taken) = Taken::take(&self.taken, &dir) else {
            bail!("the step before is not done yet in this worktree, wait for it");
        };
        let chat = chats_at_work(&sessions).any(|s| chat_works_in(s, Some(project), &dir));
        if let Some(who) = chat.then(|| "a chat".to_string()).or_else(|| busy(&dir)) {
            bail!("{who} is at work in this worktree: wait until that is done, or stop it first");
        }
        let hands = Hands {
            terminal: terminal::variables(),
            gh: find_program("gh"),
            limit: actions::LIMIT,
        };
        let done = step.run(&dir, project.default.as_ref(), &hands);
        // Also after a failure: what the lists know may not be so any more, and
        // what was missing may be there when the user tries again.
        *lock(&self.snapshot) = None;
        lock(&self.reviews).clear();
        if done.is_err() {
            terminal::forget();
        }
        let done = done?;
        Ok(json!({ "ok": true, "text": done.text, "url": done.url }))
    }

    /// Whether a chat of Argus is at work in the checkout `dir` right now, as [`Projects::act`]
    /// asks before a step there.
    pub fn chat_in(&self, ctx: &Context, dir: &Path) -> bool {
        let home = home_of(ctx);
        let sessions = self.sessions(home);
        let chats: Vec<&Session> = chats_at_work(&sessions).collect();
        if chats.is_empty() {
            return false;
        }
        let snap = self.snapshot(home, ctx, &sessions, SNAPSHOT_TTL);
        chats.iter().any(|s| chat_works_in(s, snap.project_of(s), dir))
    }

    /// Every project whose folder exists.
    pub fn infos(&self, ctx: &Context) -> Vec<ProjectInfo> {
        let home = home_of(ctx);
        let sessions = self.sessions(home);
        let snap = self.snapshot(home, ctx, &sessions, SNAPSHOT_TTL);
        snap.projects.iter().filter(|p| !p.missing).map(project_info).collect()
    }

    /// The ids that folders of a listed project would have as projects of their own, each with
    /// the id of the project they belong to: what was kept under one of them was kept before
    /// the folder became a repository, or before it was one no more.
    ///
    /// What is kept moves for good by this, so only what is certain now is in it. Left out is a
    /// folder that is not there (its disk may come back), a repository that git does not open
    /// at the moment (it is listed as a plain folder meanwhile), one that lies around the whole
    /// home, and a project that a person made: it has its own id, also while a repository
    /// around it hides it.
    pub fn formerly(&self, ctx: &Context) -> HashMap<String, String> {
        let mut found = HashMap::new();
        let Ok(stored) = ctx.stored.all() else {
            return found;
        };
        let home = home_of(ctx);
        let sessions = self.sessions(home);
        let snap = self.snapshot(home, ctx, &sessions, SNAPSHOT_TTL);
        let listed = snap.projects.iter().map(|p| p.id.as_str());
        let made = stored.iter().filter(|s| s.made).map(|s| s.id.as_str());
        let stays: HashSet<&str> = listed.chain(made).collect();
        let own = std::env::home_dir();
        let certain = |p: &Project| {
            let root = Path::new(&p.root);
            let opened = p.key_kind != "folder" || !setup::git_near(root);
            !p.missing && opened && !own.as_deref().is_some_and(|own| setup::is_around(root, own))
        };
        let roots = snap.projects.iter().map(|p| (p.root.as_str(), p));
        let folders = snap.by_folder.iter().map(|(f, i)| (f.as_str(), &snap.projects[*i]));
        let all = roots.chain(folders);
        for (folder, project) in all.filter(|(f, p)| Path::new(f).is_dir() && certain(p)) {
            let real = util::canonical(Path::new(folder));
            let keys = [
                PathBuf::from(folder),
                Path::new(folder).join(".git"),
                real.join(".git"),
                real,
            ];
            for id in keys.iter().map(|key| projects::id_of(&key.to_string_lossy())) {
                if !stays.contains(id.as_str()) {
                    found.insert(id, project.id.clone());
                }
            }
        }
        found
    }

    /// Every session, read incrementally.
    fn sessions(&self, home: &Path) -> Vec<Session> {
        lock(&self.scan).refresh(home)
    }

    /// The project list, rebuilt when older than `ttl` or when a session's
    /// folder is not in it yet.
    fn snapshot(&self, home: &Path, ctx: &Context, sessions: &[Session], ttl: Duration) -> Arc<Snapshot> {
        let mut slot = lock(&self.snapshot);
        if let Some(s) = slot.as_ref() {
            let fresh = s.built.elapsed() < ttl && !s.plain.iter().any(|root| setup::git_near(root));
            let known = sessions
                .iter()
                .all(|x| x.summary.cwd.is_empty() || s.by_folder.contains_key(&x.summary.cwd));
            if fresh && (known || s.built.elapsed() < Duration::from_secs(1)) {
                return s.clone();
            }
        }
        let graphs = (ctx.graphs)();
        // When they cannot be read the list is made without them, as before
        // there were any: the next one asks again.
        let stored = ctx.stored.all().unwrap_or_else(|e| {
            eprintln!("argus: the stored projects cannot be read: {e:#}");
            Vec::new()
        });
        let resolve = |folder: &str| -> Resolved {
            if let Some((at, r)) = lock(&self.resolved).get(folder) {
                if at.elapsed() < RESOLVE_TTL && !is_over(folder, r) {
                    return r.clone();
                }
            }
            let r = projects::resolve(folder);
            lock(&self.resolved).insert(folder.to_string(), (Instant::now(), r.clone()));
            r
        };
        let snap = Arc::new(projects::build(home, sessions, &graphs, &stored, &resolve));
        *slot = Some(snap.clone());
        snap
    }

    /// `GET projects`.
    fn list(&self, home: &Path, ctx: &Context) -> Value {
        let sessions = self.sessions(home);
        let snap = self.snapshot(home, ctx, &sessions, SNAPSHOT_TTL);
        let now = now_ms();
        let rows = rollups(&snap, &sessions, home, now);
        let mut order: Vec<usize> = (0..snap.projects.len()).collect();
        order.sort_by(|a, b| {
            rows[*b]
                .last_activity
                .cmp(&rows[*a].last_activity)
                .then_with(|| snap.projects[*a].name.cmp(&snap.projects[*b].name))
        });
        let projects: Vec<Value> = order
            .into_iter()
            .map(|i| project_json(&snap.projects[i], &rows[i]))
            .collect();
        json!({ "scanned_at": now / 1000, "projects": projects })
    }

    /// The project `id`, with a fresh list.
    fn project(&self, home: &Path, ctx: &Context, id: &str) -> Result<(Vec<Session>, Arc<Snapshot>)> {
        let sessions = self.sessions(home);
        let snap = self.snapshot(home, ctx, &sessions, SNAPSHOT_TTL);
        if snap.project(id).is_none() {
            bail!("no such project: {id}");
        }
        Ok((sessions, snap))
    }

    /// `GET projects/<id>`.
    fn detail(&self, home: &Path, ctx: &Context, id: &str, background: bool) -> Result<Value> {
        let (sessions, snap) = self.project(home, ctx, id)?;
        let p = snap.project(id).ok_or_else(|| anyhow!("no such project: {id}"))?;
        let now = now_ms();
        let rows = rollups(&snap, &sessions, home, now);
        let index = snap.projects.iter().position(|x| x.id == id).unwrap_or(0);
        let mine: Vec<&Session> = sessions
            .iter()
            .filter(|s| {
                snap.project_of(s)
                    .is_some_and(|x| x.id == id || p.holds.contains(&x.id))
            })
            .filter(|s| background || s.summary.background.is_none())
            .collect();
        let session_rows: Vec<Value> = mine
            .iter()
            .map(|s| {
                let whose = snap.project_of(s).unwrap_or(p);
                let (mut row, service) = session_json(s, whose, home, now);
                row["project_id"] = json!(whose.id);
                row["service"] = json!(service);
                row
            })
            .collect();

        // Worktree extras: owner thread, creation time, distance to the default branch.
        let default_ref = p.default.as_ref().map(|(_, r)| r.clone());
        let extras = par_map(&p.worktrees, projects::THREADS, |w| {
            let path = Path::new(&w.entry.path);
            let admin = admin_dir(path);
            let owner = admin.as_ref().and_then(|a| owner_thread(a));
            let created = admin
                .as_ref()
                .and_then(|a| std::fs::metadata(a).ok())
                .map_or(0, |m| util::mtime_ms(&m) / 1000);
            let distance = match (&default_ref, w.missing) {
                (Some(r), false) => git::behind_ahead(path, r),
                _ => None,
            };
            (owner, created, distance)
        });
        let codex_root = canonical_root(&snap.config.worktree_root);
        let worktrees: Vec<Value> = p
            .worktrees
            .iter()
            .zip(extras)
            .enumerate()
            .map(|(i, (w, (owner, created, distance)))| {
                let kind = if i == 0 {
                    "main"
                } else if owner.is_some() || managed_layout(&codex_root, &w.entry.path) {
                    "codex"
                } else {
                    "linked"
                };
                let st = w.status.as_ref();
                let (behind_default, ahead_default) = distance.unwrap_or((0, 0));
                json!({
                    "path": w.entry.path, "name": util::base_name(&w.entry.path), "kind": kind,
                    "branch": w.entry.branch, "head": w.entry.head, "detached": w.entry.detached,
                    "locked": w.entry.locked, "missing": w.missing, "dirty": w.dirty(),
                    "changed_files": st.map(|s| s.changed.iter().take(CHANGED_FILES).cloned().collect::<Vec<_>>()).unwrap_or_default(),
                    "upstream": st.and_then(|s| s.upstream.clone()),
                    "ahead": st.map_or(0, |s| s.ahead), "behind": st.map_or(0, |s| s.behind),
                    "ahead_default": ahead_default, "behind_default": behind_default,
                    "owner_session": owner, "created_at": created,
                })
            })
            .collect();

        let branches = branches_json(p);
        Ok(json!({
            "project": project_json(p, &rows[index]),
            "sessions": session_rows,
            "worktrees": worktrees,
            "branches": branches,
        }))
    }

    /// `GET projects/<id>/commits`.
    fn commits(&self, home: &Path, ctx: &Context, id: &str, limit: usize) -> Result<Value> {
        let (sessions, snap) = self.project(home, ctx, id)?;
        let p = snap.project(id).ok_or_else(|| anyhow!("no such project: {id}"))?;
        let Some(main) = p.worktrees.iter().find(|w| !w.missing) else {
            return Ok(json!({ "head": null, "commits": [], "wip": [] }));
        };
        let dir = Path::new(&main.entry.path);
        let head = git::text(dir, &["rev-parse", "--verify", "--quiet", "HEAD"]);
        let n = format!("-n{limit}");
        let out = git::run(
            dir,
            &[
                "log",
                "--exclude=refs/stash",
                "--exclude=refs/notes/*",
                "--exclude=refs/prefetch/*",
                "--all",
                "--topo-order",
                &n,
                "--no-color",
                "--no-show-signature",
                "--format=%H%x1f%P%x1f%an%x1f%at%x1f%ct%x1f%D%x1f%s%x1f%(trailers:key=Co-authored-by,valueonly,separator=%x1d)%x1e",
                "--",
            ],
        )
        .unwrap_or_default();
        // Sessions of this project: the commits their `git commit` printed
        // (static), and the commits between their start and their worktree's
        // HEAD, for the time window (inferred).
        let mine: Vec<&Session> = sessions
            .iter()
            .filter(|s| s.summary.background.is_none())
            .filter(|s| snap.project_of(s).is_some_and(|x| x.id == id))
            .collect();
        // Many sessions start at the same commit: git is asked once for each way.
        let mut of_folder: HashMap<&str, Option<&projects::Worktree>> = HashMap::new();
        let ways: Vec<Option<(&str, &str)>> = mine
            .iter()
            .map(|s| {
                let cwd = s.summary.cwd.as_str();
                let w = *of_folder.entry(cwd).or_insert_with(|| p.worktree_of(cwd));
                Some((s.summary.git_sha.as_deref()?, w?.entry.head.as_str()))
            })
            .collect();
        let each: Vec<(&str, &str)> = ways
            .iter()
            .flatten()
            .copied()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect();
        let found: Vec<HashSet<String>> = par_map(&each, projects::THREADS, |(start, head)| {
            git::run(dir, &["rev-list", "-n", "1000", &format!("{start}..{head}"), "--"])
                .map(|b| String::from_utf8_lossy(&b).lines().map(String::from).collect())
                .unwrap_or_default()
        });
        let found: HashMap<(&str, &str), HashSet<String>> = each.into_iter().zip(found).collect();
        let none = HashSet::new();
        let reached: Vec<&HashSet<String>> = ways
            .iter()
            .map(|way| way.as_ref().and_then(|way| found.get(way)).unwrap_or(&none))
            .collect();
        let heads: HashMap<&str, &str> = p
            .worktrees
            .iter()
            .map(|w| (w.entry.head.as_str(), w.entry.path.as_str()))
            .collect();
        let text = String::from_utf8_lossy(&out);
        let commits: Vec<Value> = text
            .split('\u{1e}')
            .filter_map(|rec| {
                let f: Vec<&str> = rec.trim_start_matches('\n').split('\u{1f}').collect();
                if f.len() < 7 || f[0].is_empty() {
                    return None;
                }
                let sha = f[0];
                let refs: Vec<String> = f[5]
                    .split(", ")
                    .map(str::trim)
                    .filter(|r| !r.is_empty())
                    .map(String::from)
                    .collect();
                let trailers: Vec<&str> = f.get(7).map(|t| t.split('\u{1d}').collect()).unwrap_or_default();
                // The branch prefix speaks for a commit only when every branch
                // at it is an agent's: a `codex/x` made from `main` does not
                // make main's commit Codex's.
                let names: Vec<&str> = refs
                    .iter()
                    .map(|r| r.strip_prefix("HEAD -> ").unwrap_or(r))
                    .filter(|n| !n.starts_with("tag: ") && *n != "HEAD")
                    .collect();
                let branch = names
                    .iter()
                    .all(|n| agents::from_branch(n).is_some())
                    .then(|| names.first().copied())
                    .flatten();
                let agent = agents::agent_of(&trailers, branch, heads.get(sha).copied());
                let committed: i64 = f[4].parse().unwrap_or(0);
                let (session, method) = commit_session(sha, committed, &mine, &reached);
                Some(json!({
                    "sha": sha,
                    "parents": f[1].split_whitespace().collect::<Vec<_>>(),
                    "refs": refs,
                    "author": f[2],
                    "at": f[3].parse::<i64>().unwrap_or(0),
                    "subject": f[6],
                    "agent": agent,
                    "session": session,
                    "session_method": method,
                }))
            })
            .collect();
        let wip: Vec<Value> = p
            .worktrees
            .iter()
            .filter(|w| w.dirty() > 0)
            .map(|w| json!({ "worktree": w.entry.path, "branch": w.entry.branch, "head": w.entry.head, "dirty": w.dirty() }))
            .collect();
        Ok(json!({ "head": head, "commits": commits, "wip": wip }))
    }

    /// The worktree `path` of project `id`, as git names it. Refused when the file `.git` in it
    /// leads to another repository than the project's: whoever works there can write it, and a
    /// step would start what the settings of that one name.
    fn worktree(
        &self,
        home: &Path,
        ctx: &Context,
        id: &str,
        path: &str,
    ) -> Result<(Vec<Session>, Arc<Snapshot>, PathBuf)> {
        let sessions = self.sessions(home);
        // One that a chat or the Board has just made is not in a list from before.
        for ttl in [SNAPSHOT_TTL, Duration::ZERO] {
            let snap = self.snapshot(home, ctx, &sessions, ttl);
            let project = snap.project(id).ok_or_else(|| anyhow!("no such project: {id}"))?;
            if let Some(found) = project.worktree(path).filter(|w| !w.missing) {
                let dir = PathBuf::from(&found.entry.path);
                // One that the user moved has no note of the new place, and git finds its way.
                if Place::known(Path::new(&project.root), &dir).is_ok_and(|place| !place.points_back()) {
                    bail!("{CHANGED}");
                }
                return Ok((sessions, snap, dir));
            }
            // Git says why it takes a folder for no repository: that may belong
            // to somebody else.
            if project.key_kind == "folder" && canonical_root(Path::new(path)) == Path::new(&project.root) {
                git::run(Path::new(path), &["rev-parse", "--git-dir"])?;
            }
        }
        bail!("`worktree` is not one of the project's worktrees")
    }

    /// A prepared review of a worktree of project `id` (reused for 5 s).
    fn review(&self, home: &Path, ctx: &Context, id: &str, worktree: &str) -> Result<Arc<review::Review>> {
        let (_, snap, dir) = self.worktree(home, ctx, id, worktree)?;
        let key = (id.to_string(), dir.to_string_lossy().into_owned());
        if let Some((at, r)) = lock(&self.reviews).get(&key) {
            if at.elapsed() < REVIEW_TTL {
                return Ok(r.clone());
            }
        }
        let default = snap.project(id).and_then(|p| p.default.as_ref());
        let r = Arc::new(review::prepare(&dir, default.map(|(_, r)| r.as_str()))?);
        let mut reviews = lock(&self.reviews);
        reviews.retain(|_, (at, _)| at.elapsed() < REVIEW_TTL);
        reviews.insert(key, (Instant::now(), r.clone()));
        Ok(r)
    }

    /// The trace of thread `id`, read from where it was left.
    fn trace_of(&self, session: &Session) -> Option<(Vec<rollout::Event>, String)> {
        let meta = std::fs::metadata(&session.path).ok()?;
        let (size, mtime) = (meta.len(), util::mtime_ms(&meta));
        let mut traces = lock(&self.traces);
        let id = session.id().to_string();
        let plain = session.path.extension().is_some_and(|e| e == "jsonl");
        let reusable = traces.get(&id).is_some_and(|t| {
            t.path == session.path
                && (if plain {
                    size >= t.offset
                } else {
                    size == t.size && mtime == t.mtime
                })
        });
        if !reusable {
            traces.remove(&id);
        }
        // What the thread did before an edit stands first. Nothing is written there any more.
        let begin = || {
            let mut trace = Trace::default();
            for earlier in &session.earlier {
                _ = feed(earlier, 0, &mut trace);
                trace.next_file();
            }
            trace
        };
        let entry = traces.entry(id).or_insert_with(|| TraceEntry {
            path: session.path.clone(),
            size: 0,
            mtime: -1,
            offset: 0,
            trace: begin(),
            used: Instant::now(),
        });
        if entry.size != size || entry.mtime != mtime {
            entry.offset = feed(&session.path, entry.offset, &mut entry.trace).ok()?;
            entry.size = size;
            entry.mtime = mtime;
        }
        entry.used = Instant::now();
        let out = (entry.trace.events.clone(), entry.trace.cwd.clone());
        if traces.len() > TRACES_KEPT {
            if let Some(oldest) = traces.iter().min_by_key(|(_, t)| t.used).map(|(k, _)| k.clone()) {
                traces.remove(&oldest);
            }
        }
        Some(out)
    }

    /// `GET sessions/<id>/trace[?after=<seq>]`.
    fn trace(&self, home: &Path, id: &str, after: Option<i64>) -> Result<Value> {
        let sessions = self.sessions(home);
        let session = sessions
            .iter()
            .find(|s| s.id() == id)
            .ok_or_else(|| anyhow!("no such session: {id}"))?;
        let (events, cwd) = self
            .trace_of(session)
            .ok_or_else(|| anyhow!("the session's file could not be read"))?;
        let status = session.status(home, now_ms());
        let (picked, truncated): (Vec<Value>, bool) = match after {
            Some(after) if after >= 0 => {
                // Events after `after`, and earlier ones that changed since
                // the event `after` was made (a command that finished).
                let mark = events.get(after as usize).map_or(u64::MAX, |e| e.created);
                let mut picked: Vec<(usize, &rollout::Event)> = events
                    .iter()
                    .enumerate()
                    .filter(|(i, e)| *i as i64 > after || e.updated > mark)
                    .collect();
                let truncated = picked.len() > MAX_EVENTS;
                picked.truncate(MAX_EVENTS);
                (picked.into_iter().map(|(i, e)| e.json(i)).collect(), truncated)
            }
            _ => {
                let skip = events.len().saturating_sub(MAX_EVENTS);
                let picked = events.iter().enumerate().skip(skip).map(|(i, e)| e.json(i)).collect();
                (picked, skip > 0)
            }
        };
        let cwd = if session.summary.cwd.is_empty() {
            cwd
        } else {
            session.summary.cwd.clone()
        };
        Ok(json!({
            "id": session.id(), "title": session.title(), "cwd": cwd, "model": session.summary.model,
            "status": status, "truncated": truncated, "events": picked,
        }))
    }

    /// `GET sessions`: the sessions of every project, newest first.
    fn all_sessions(&self, home: &Path, ctx: &Context, limit: usize) -> Value {
        let sessions = self.sessions(home);
        let snap = self.snapshot(home, ctx, &sessions, SNAPSHOT_TTL);
        let now = now_ms();
        let mut mine: Vec<&Session> = sessions.iter().filter(|s| s.summary.background.is_none()).collect();
        let total = mine.len();
        mine.sort_by(|a, b| b.updated_at().cmp(&a.updated_at()).then_with(|| a.id().cmp(b.id())));
        mine.truncate(limit);
        let rows: Vec<Value> = mine
            .into_iter()
            .filter_map(|s| {
                let project = snap.project_of(s)?;
                let (mut row, service) = session_json(s, project, home, now);
                row["project_id"] = json!(project.id);
                row["project"] = json!(project.name);
                row["service"] = json!(service);
                Some(row)
            })
            .collect();
        json!({ "at": now / 1000, "total": total, "sessions": rows })
    }

    /// `GET live`.
    fn live(&self, home: &Path, ctx: &Context) -> Value {
        let sessions = self.sessions(home);
        let now = now_ms();
        let picked: Vec<(&Session, &'static str)> = sessions
            .iter()
            .filter(|s| s.summary.background.is_none())
            .map(|s| (s, s.status(home, now)))
            .filter(|(s, status)| match *status {
                "running" | "waiting" => true,
                "stalled" => now - s.activity_ms() <= LIVE_STALLED_MS,
                "done" | "failed" | "interrupted" => now - s.activity_ms() <= LIVE_FINISHED_MS,
                _ => false,
            })
            .take(LIVE_MAX)
            .collect();
        // Any list that already maps these sessions' folders will do (it is
        // polled every second); else one is built from every session, so it
        // serves `projects` too.
        let existing = lock(&self.snapshot).clone();
        let snap = match existing {
            _ if picked.is_empty() => None,
            Some(s)
                if picked
                    .iter()
                    .all(|(x, _)| x.summary.cwd.is_empty() || s.by_folder.contains_key(&x.summary.cwd)) =>
            {
                Some(s)
            }
            _ => Some(self.snapshot(home, ctx, &sessions, SNAPSHOT_TTL)),
        };
        let rows: Vec<Value> = picked
            .iter()
            .map(|(s, status)| {
                let project = snap.as_ref().and_then(|snap| snap.project_of(s));
                let last = self.trace_of(s).and_then(|(events, _)| {
                    let n = events.len();
                    events
                        .last()
                        .map(|e| json!({ "seq": n - 1, "kind": e.kind, "title": e.title, "at": e.at }))
                });
                json!({
                    "id": s.id(), "project_id": project.map(|p| p.id.clone()),
                    "project": project.map(|p| p.name.clone()),
                    "title": s.title(), "model": s.summary.model, "status": status,
                    "started_at": s.summary.created_at, "updated_at": s.updated_at(),
                    "turns": s.summary.turns, "tokens": s.summary.tokens().json(),
                    "context_fill": s.summary.context_fill(), "last_event": last,
                    "service": project.map_or_else(String::new, |p| p.service_of(&s.summary.cwd, None)),
                })
            })
            .collect();
        json!({ "at": now / 1000, "sessions": rows })
    }
}

/// The chats of Argus that have a turn going on.
fn chats_at_work(sessions: &[Session]) -> impl Iterator<Item = &Session> {
    let now = now_ms();
    sessions.iter().filter(move |s| s.client() == "argus" && s.at_work(now))
}

/// Whether the checkout that the chat `s` of `project` works in is `dir`: its folder is in there,
/// and in no other checkout that lies deeper. `dir` itself is in no list yet when it was made a
/// moment ago.
fn chat_works_in(s: &Session, project: Option<&Project>, dir: &Path) -> bool {
    let (dir, cwd) = (canonical_root(dir), canonical_root(Path::new(&s.summary.cwd)));
    let known = project.and_then(|project| project.worktree_of(&s.summary.cwd));
    let known = known.map(|at| canonical_root(Path::new(&at.entry.path)));
    cwd.starts_with(&dir) && known.is_none_or(|at| at == dir || !at.starts_with(&dir))
}

/// Per-project numbers from its sessions.
#[derive(Debug, Default, Clone)]
struct Rollup {
    sessions: i64,
    running: i64,
    waiting: i64,
    last_activity: i64,
    state: &'static str,
}

/// The states of a project, the one that matters most last.
const STATES: [&str; 4] = ["idle", "working", "finished", "needs_you"];

/// Roll the sessions (not Codex's background threads) up per project:
/// counts, last activity, and the state `needs_you` > `finished` > `working` > `idle`.
fn rollups(snap: &Snapshot, sessions: &[Session], home: &Path, now: i64) -> Vec<Rollup> {
    let mut rows = vec![Rollup::default(); snap.projects.len()];
    let index: HashMap<&str, usize> = snap
        .projects
        .iter()
        .enumerate()
        .map(|(i, p)| (p.id.as_str(), i))
        .collect();
    let mut flags = vec![(false, false, false); snap.projects.len()];
    for s in sessions.iter().filter(|s| s.summary.background.is_none()) {
        let Some(i) = snap.project_of(s).and_then(|p| index.get(p.id.as_str())) else {
            continue;
        };
        let r = &mut rows[*i];
        r.sessions += 1;
        r.last_activity = r.last_activity.max(s.updated_at());
        let status = s.status(home, now);
        let recent = now - s.activity_ms() <= LIVE_FINISHED_MS;
        match status {
            "running" => {
                r.running += 1;
                flags[*i].2 = true;
            }
            "waiting" => {
                r.waiting += 1;
                flags[*i].0 = true;
            }
            "done" | "failed" | "interrupted" | "idle" if recent && s.summary.turns > 0 => flags[*i].1 = true,
            _ => {}
        }
    }
    for (r, (needs, finished, working)) in rows.iter_mut().zip(flags) {
        r.state = if needs {
            "needs_you"
        } else if finished {
            "finished"
        } else if working {
            "working"
        } else {
            "idle"
        };
    }
    // An open project counts what lies in its folder as well.
    let own = rows.clone();
    for (r, p) in rows.iter_mut().zip(&snap.projects).filter(|(_, p)| p.holds.len() > 1) {
        let held = p.holds.iter().filter(|id| **id != p.id);
        for held in held.filter_map(|id| Some(&own[*index.get(id.as_str())?])) {
            r.sessions += held.sessions;
            r.running += held.running;
            r.waiting += held.waiting;
            r.last_activity = r.last_activity.max(held.last_activity);
            let rank = |state: &str| STATES.iter().position(|s| *s == state);
            if rank(held.state) > rank(r.state) {
                r.state = held.state;
            }
        }
    }
    rows
}

/// Whether what is remembered of `folder` is over: it was no repository and there is one now,
/// or it was gone and is back.
fn is_over(folder: &str, known: &Resolved) -> bool {
    match known {
        Resolved::Git(_) => false,
        Resolved::Folder(_) => setup::git_near(Path::new(folder)),
        Resolved::Missing => Path::new(folder).is_dir(),
    }
}

fn project_info(p: &Project) -> ProjectInfo {
    ProjectInfo {
        id: p.id.clone(),
        name: p.name.clone(),
        root: PathBuf::from(&p.root),
        git: p.key_kind == "git",
        default_branch: p.default.clone(),
        worktrees: p
            .worktrees
            .iter()
            .filter(|w| !w.missing)
            .map(|w| PathBuf::from(&w.entry.path))
            .collect(),
    }
}

fn project_json(p: &Project, r: &Rollup) -> Value {
    json!({
        "id": p.id, "name": p.name, "root": p.root, "key_kind": p.key_kind, "missing": p.missing,
        "remote_url": p.remote_url, "default_branch": p.default.as_ref().map(|(b, _)| b.clone()),
        "current_branch": p.current_branch, "sessions": r.sessions, "running": r.running, "waiting": r.waiting,
        "worktrees": p.worktrees.len(), "dirty_worktrees": p.worktrees.iter().filter(|w| w.dirty() > 0).count(),
        "last_activity": r.last_activity, "state": r.state,
        "graph": p.graph.as_ref().map(|g| json!({ "files": g.files, "symbols": g.symbols })),
        "services": p.services, "made": p.made, "opened": p.opened, "holds": p.holds,
    })
}

/// A session as the lists give it, and its `service`: the path of the project's
/// service its folder is in, "" when it is in none. The caller puts it at the
/// end of the row, after the keys an older engine gave.
fn session_json(s: &Session, p: &Project, home: &Path, now: i64) -> (Value, String) {
    let m = &s.summary;
    let worktree = p.worktree_of(&m.cwd);
    let service = p.service_of(&m.cwd, worktree);
    let row = json!({
        "id": m.id, "title": s.title(), "client": s.client(), "cwd": m.cwd,
        "worktree": worktree.map(|w| w.entry.path.clone()),
        "branch": m.git_branch, "start_sha": m.git_sha, "model": m.model, "effort": m.effort,
        "created_at": m.created_at, "updated_at": s.updated_at(), "ended_at": m.ended_at,
        "turns": m.turns, "status": s.status(home, now), "tokens": m.tokens().json(),
        "context_fill": m.context_fill(), "parent_id": m.parent_id, "background": m.background.is_some(),
        "archived": s.archived, "files_touched": m.files.len(), "commits": m.commits,
    });
    (row, service)
}

/// Branches of a project: local first, then remote, newest commit first in each.
fn branches_json(p: &Project) -> Vec<Value> {
    let Some(main) = p.worktrees.iter().find(|w| !w.missing) else {
        return Vec::new();
    };
    let merged: HashSet<String> = match &p.default {
        Some((_, r)) => {
            let merged_arg = format!("--merged={r}");
            git::run(
                Path::new(&main.entry.path),
                &[
                    "for-each-ref",
                    &merged_arg,
                    "--format=%(refname)",
                    "refs/heads",
                    "refs/remotes",
                ],
            )
            .map(|b| String::from_utf8_lossy(&b).lines().map(String::from).collect())
            .unwrap_or_default()
        }
        None => HashSet::new(),
    };
    let mut refs: Vec<&git::RefEntry> = p
        .refs
        .iter()
        .filter(|r| r.symref.is_none() && !r.refname.ends_with("/HEAD"))
        .collect();
    refs.sort_by(|a, b| {
        let remote = |r: &git::RefEntry| r.refname.starts_with("refs/remotes/");
        remote(a)
            .cmp(&remote(b))
            .then_with(|| b.committed_at.cmp(&a.committed_at))
            .then_with(|| a.refname.cmp(&b.refname))
    });
    refs.into_iter()
        .map(|r| {
            let remote = r.refname.starts_with("refs/remotes/");
            let name = r
                .refname
                .strip_prefix("refs/heads/")
                .or_else(|| r.refname.strip_prefix("refs/remotes/"))
                .unwrap_or(&r.refname);
            let checked_out_in = (!remote)
                .then(|| {
                    p.worktrees
                        .iter()
                        .find(|w| w.entry.branch.as_deref() == Some(name))
                        .map(|w| w.entry.path.clone())
                })
                .flatten();
            let agent = agents::agent_of(&r.coauthors, Some(name), checked_out_in.as_deref());
            json!({
                "name": name, "tip": r.tip, "upstream": r.upstream, "last_commit_at": r.committed_at,
                "merged": merged.contains(&r.refname), "checked_out_in": checked_out_in,
                "agent": agent, "remote": remote,
            })
        })
        .collect()
}

/// The session that made a commit: `static` when its `git commit` printed the
/// sha; `inferred` when the commit is between the session's start and its
/// worktree's HEAD and its time falls in the session's window (from its start
/// to its last line, plus a minute), for exactly one session, or for exactly
/// one of them that ran a `git commit`. Otherwise none: never a guess between two.
fn commit_session(
    sha: &str,
    committed_at: i64,
    sessions: &[&Session],
    reached: &[&HashSet<String>],
) -> (Option<String>, Option<&'static str>) {
    if let Some(s) = sessions.iter().find(|s| {
        s.summary
            .commit_shas
            .iter()
            .any(|short| sha.starts_with(short.as_str()))
    }) {
        return (Some(s.id().to_string()), Some(argus_core::method::STATIC));
    }
    let within: Vec<&&Session> = sessions
        .iter()
        .zip(reached)
        .filter(|(s, reach)| {
            let start = s.summary.created_at;
            reach.contains(sha) && start > 0 && committed_at >= start && committed_at <= s.updated_at() + 60
        })
        .map(|(s, _)| s)
        .collect();
    let committing: Vec<&&Session> = within.iter().copied().filter(|s| s.summary.commits > 0).collect();
    let one = match (within.as_slice(), committing.as_slice()) {
        ([s], _) | (_, [s]) => Some(s),
        _ => None,
    };
    match one {
        Some(s) => (Some(s.id().to_string()), Some(argus_core::method::INFERRED)),
        None => (None, None),
    }
}

/// A linked worktree's admin folder (`<common>/worktrees/<name>`), from the
/// `gitdir:` line of its `.git` file. `None` for a main worktree.
fn admin_dir(worktree: &Path) -> Option<PathBuf> {
    let text = std::fs::read_to_string(worktree.join(".git")).ok()?;
    let dir = text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim();
    let dir = Path::new(dir);
    let dir = if dir.is_absolute() {
        dir.to_path_buf()
    } else {
        worktree.join(dir)
    };
    Some(dir)
}

/// The thread that owns a Codex worktree: `ownerThreadId` of
/// `<admin>/codex-thread.json` (codex-rs worktree/src/metadata.rs).
fn owner_thread(admin: &Path) -> Option<String> {
    let text = std::fs::read_to_string(admin.join("codex-thread.json")).ok()?;
    let v: Value = serde_json::from_str(&text).ok()?;
    v.get("ownerThreadId")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
        .map(String::from)
}

fn canonical_root(root: &Path) -> PathBuf {
    util::canonical(root)
}

/// True for Codex's managed layout: `<root>/<4 hex>/<repo folder>`.
fn managed_layout(root: &Path, path: &str) -> bool {
    let path = util::canonical(Path::new(path));
    let Ok(rest) = path.strip_prefix(root) else {
        return false;
    };
    let parts: Vec<_> = rest.components().collect();
    parts.len() >= 2
        && parts[0]
            .as_os_str()
            .to_str()
            .is_some_and(|b| b.len() == 4 && b.chars().all(|c| c.is_ascii_hexdigit()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routes() {
        assert!(Projects::handles("projects"));
        assert!(Projects::handles("projects/ab12"));
        assert!(Projects::handles("projects/ab12/commits"));
        assert!(Projects::handles("projects/ab12/review"));
        assert!(Projects::handles("projects/ab12/review/diff"));
        assert!(Projects::handles("projects/ab12/git") && Projects::acts("projects/ab12/git"));
        assert!(!Projects::acts("projects/ab12/review") && !Projects::acts("projects"));
        assert!(Projects::handles("sessions/uuid/trace"));
        assert!(Projects::handles("live"));
        assert!(Projects::handles("sessions"));
        assert!(!Projects::handles("sessions/uuid/requests"));
        assert!(!Projects::handles("projects/a/b/c"));
        assert!(!Projects::handles("projects/a%2Fb"));
        assert!(!Projects::handles("status"));
    }

    #[test]
    fn no_codex_home_gives_empty_lists() {
        let p = Projects::new();
        let graphs = || Vec::new();
        let ctx = Context {
            codex_home: None,
            graphs: &graphs,
            stored: &NoShelf,
        };
        assert_eq!(p.get(&ctx, "projects", "").unwrap()["projects"], json!([]));
        assert_eq!(p.get(&ctx, "live", "").unwrap()["sessions"], json!([]));
        assert_eq!(p.get(&ctx, "sessions", "").unwrap()["sessions"], json!([]));
        assert!(p.get(&ctx, "projects/abc", "").is_err());
    }

    fn session(id: &str, start: i64, last_ms: i64, commits: i64, shas: &[&str]) -> Session {
        let summary = rollout::Summary {
            id: id.to_string(),
            created_at: start,
            last_line_ms: last_ms,
            commits,
            commit_shas: shas.iter().map(|s| s.to_string()).collect(),
            ..rollout::Summary::default()
        };
        Session {
            path: PathBuf::from("/x"),
            earlier: Vec::new(),
            archived: false,
            mtime_ms: last_ms,
            summary: Arc::new(summary),
            name: None,
        }
    }

    #[test]
    fn commit_sessions_static_then_inferred_never_a_guess() {
        let a = session("a", 100, 200_000, 1, &["abc1234"]);
        let b = session("b", 100, 200_000, 0, &[]);
        let c = session("c", 1000, 2_000_000, 0, &[]);
        let reach = |shas: &[&str]| shas.iter().map(|s| s.to_string()).collect::<HashSet<String>>();
        let sessions = [&a, &b, &c];
        let reached = [reach(&["abc1234ff", "e1"]), reach(&["e1", "e2"]), reach(&["e3"])];
        let reached: Vec<&HashSet<String>> = reached.iter().collect();
        // Printed by `git commit`: static.
        assert_eq!(
            commit_session("abc1234ff", 150, &sessions, &reached),
            (Some("a".to_string()), Some("static"))
        );
        // Two sessions reach it in their windows; one of them committed.
        assert_eq!(
            commit_session("e1", 150, &sessions, &reached),
            (Some("a".to_string()), Some("inferred"))
        );
        // Only one reaches it.
        assert_eq!(
            commit_session("e2", 150, &sessions, &reached),
            (Some("b".to_string()), Some("inferred"))
        );
        // Reached, but outside the window.
        assert_eq!(commit_session("e3", 150, &sessions, &reached), (None, None));
        // Reached by nobody.
        assert_eq!(commit_session("zz", 150, &sessions, &reached), (None, None));
    }

    #[test]
    fn managed_layout_needs_a_hex_bucket() {
        let root = Path::new("/nonexistent-root");
        assert!(managed_layout(root, "/nonexistent-root/ab12/repo"));
        assert!(!managed_layout(root, "/nonexistent-root/repo"));
        assert!(!managed_layout(root, "/elsewhere/ab12/repo"));
    }
}
