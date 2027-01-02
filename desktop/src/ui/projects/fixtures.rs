//! Sample answers for the pages that show sessions, projects, the board and code reviews, to work
//! on the app without a daemon that has any.
//!
//! **Debug builds only:** `ARGUS_DESKTOP_FIXTURES=1` makes every project API call of these
//! views read `desktop/fixtures/projects/*.json` instead of the daemon. Another folder can be set
//! with `ARGUS_DESKTOP_FIXTURES_DIR`; what it does not have comes from this one, so the states of a
//! page are small folders (`desktop/fixtures/chat-*`). The files follow DESIGN.md section 4 exactly;
//! the router below adds only what the daemon does with query parameters (`background`, `limit`,
//! `after`) and its 400 for an unknown worktree. Release builds ignore the switch.
//!
//! | Path | File |
//! |---|---|
//! | `projects` | `projects.json` |
//! | `projects/<id>[?background=1]` | `project-<id>.json` (background sessions dropped unless asked) |
//! | `projects/<id>/commits?limit=N` | `commits-<id>.json` (first N commits) |
//! | `sessions/<id>/trace[?after=S]` | `trace-<id>.json`, else `trace-default.json` |
//! | `projects/<id>/review?worktree=P` | `review-<id>-<name of P>.json` (the worktree's `name` in `project-<id>.json`), else 400 |
//! | `projects/<id>/review/diff?worktree=P&path=F` | `diff-<id>-<name of P>-<F with non-alphanumerics as _>.json`, else `diff-default.json` |
//! | `projects/<id>/git?worktree=P[&pr=1]` | `git-<id>-<name of P>.json` (`pr` only when asked), else 400 |
//! | `sessions` | the sessions of every `project-<id>.json` |
//! | `chat` | `chat.json`, with the chats that `open` names |
//! | `chat/threads?project=P&search=S&archived=1&cursor=C` | `chat-threads.json` |
//! | `chat/<id>[?after=R&epoch=E]` | `chat-<id>.json` (none: nothing was said), with the chat of `chat-threads.json` |
//! | `live`, `reviews`, `providers` | `<path>.json` |
//! | `board[?project=<id>]` | `board.json` (the issues and contexts of the project), with the columns of `columns-<id>.json` (none: the default six) |
//! | `board/issues/<id>/after[?remote=1]` | `issue-after-<id>.json` (none: nothing is known); its pull request only once it was asked for with `remote=1` |
//! | `schema?repo=R` (a POST with the folder in its body) | `schema-<name of R>.json` (none: no database) |
//! | `profiles?repo=R` | `profiles-<name of R>.json` (none: no profile) |
//! | `profiles/<id>/calls`, `profiles/<id>/hot` | `profile-calls-<id>.json`, `profile-hot-<id>.json` |
//! | `reviewer[?project=<id>]` | `reviewer-<id>.json` (a project with a rule of its own), else `reviewer.json` |
//! | `board/issues/<id>/place` | `issue-place-<id>.json` (none: what its project in `projects.json` says) |
//! | `board/issues/<id>/items[?after=S]` | `issue-items-<id>.json` (none: no conversation yet) with the issue of `board.json` |
//! | `providers/<id>/models` | `provider-models-<id>.json` |
//! | `usage/series?range=R` | `usage-R.json` |
//! | `reviewer/targets` | `reviewer-targets.json` |
//! | `reviews/<id>[?after=S]`, `reviews/<id>/github` | `agent-review-<id>.json`, `agent-review-github.json` |
//! | `team`, `team/workspaces/<id>[/channel]` | `team.json`, `team-workspace-<id>.json`, `team-channel-<id>.json` (`ui/team/samples.rs`) |
//!
//! A project of `projects.json` without a file of its own has no sessions, worktrees or branches.
//!
//! **Times.** The times of `board.json` (`started_at`, `updated_at`) and of the conversations of
//! its issues (`at`) were written down at [`BOARD_NOW`] and count from the moment the samples are
//! first read: a run that goes on has gone on for minutes, not since the day the file was made.
//! The chats do the same from the `now` of their own files.
//!
//! **Changes.** The calls of 0.6.0 that write are answered as the engine answers them, and what
//! they change is kept in memory ([`Changes`]) until the app quits; no file is written:
//! `POST board/columns?project=<id>`, `POST board/issues`, `POST board/issues/<id>`,
//! `POST projects`, `POST projects/<id>` and `DELETE projects/<id>`. Of 0.7.0: a run with
//! `queue` (`POST board/issues/<id>/run`: the plan is approved, or its queue goes on),
//! `POST board/issues/<id>/stop`, and `POST` and `DELETE board/issues/<id>/refine`. Of 0.8.0:
//! what the page of a team does without a dialog (`ui/team/samples.rs`). Every other change is
//! refused ([`read_only`]).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};

use serde_json::{Value, json};

use crate::api::ApiError;
use crate::api::board::{KINDS, default_columns};
use crate::scope::lies_in;
use crate::state::content_hash;
use crate::theme::StatusColor;
use crate::ui::team::samples as team_samples;

/// True when the fixture switch is on (debug builds with `ARGUS_DESKTOP_FIXTURES=1`).
#[cfg(debug_assertions)]
pub fn enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var("ARGUS_DESKTOP_FIXTURES").is_ok_and(|v| v == "1"))
}

/// Release builds never read fixtures: the switch is a constant, so the fixture branches of the
/// views compile away.
#[cfg(not(debug_assertions))]
pub const fn enabled() -> bool {
    false
}

/// The fixture folder: `ARGUS_DESKTOP_FIXTURES_DIR`, else `desktop/fixtures/projects` of the
/// checkout this debug build came from (release builds do not record the checkout path).
pub fn dir() -> PathBuf {
    std::env::var_os("ARGUS_DESKTOP_FIXTURES_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(default_dir)
}

#[cfg(debug_assertions)]
fn default_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/projects")
}

#[cfg(not(debug_assertions))]
fn default_dir() -> PathBuf {
    PathBuf::from("fixtures/projects")
}

/// The fixture answer of an API path (relative to the API prefix, query string included).
pub fn get_bytes(path: &str) -> Result<Vec<u8>, ApiError> {
    get_bytes_in(&dir(), path)
}

/// What a `POST` answers while fixtures are shown: see [`Changes`].
pub fn post(path: &str, body: &Value) -> Result<Value, ApiError> {
    change_in(&dir(), &mut changes(), "POST", path, body)
}

/// What a `DELETE` answers while fixtures are shown.
pub fn delete(path: &str) -> Result<Value, ApiError> {
    change_in(&dir(), &mut changes(), "DELETE", path, &Value::Null)
}

/// What was changed while the samples are shown, on top of the files. The app holds one of these
/// until it quits; a test has its own.
#[derive(Debug, Default)]
pub struct Changes {
    /// Issues as they were created or changed, by id.
    issues: BTreeMap<String, Value>,
    /// The columns of a project's board as they were saved, by project id.
    columns: BTreeMap<String, Value>,
    /// Projects as they were made or changed, by id; `Null`: removed.
    projects: BTreeMap<String, Value>,
    /// Issues whose pull request was looked for (`after?remote=1`).
    asked: BTreeSet<String>,
    /// What a model proposes for one task of an issue, by issue id, with how often the
    /// conversation was asked for since: a proposal is "written" for the first two answers.
    refines: BTreeMap<String, (Value, u32)>,
    /// What was posted, fetched and answered in a workspace of the team.
    team: team_samples::Changes,
}

fn changes() -> MutexGuard<'static, Changes> {
    static CHANGES: Mutex<Changes> = Mutex::new(Changes {
        issues: BTreeMap::new(),
        columns: BTreeMap::new(),
        projects: BTreeMap::new(),
        asked: BTreeSet::new(),
        refines: BTreeMap::new(),
        team: team_samples::Changes::new(),
    });
    CHANGES.lock().unwrap_or_else(PoisonError::into_inner)
}

fn not_found(what: &str) -> ApiError {
    ApiError::Status {
        status: 404,
        message: format!("no fixture for {what}"),
    }
}

/// What a change answers while fixtures are shown.
pub fn read_only() -> ApiError {
    bad_request("sample data cannot be changed")
}

fn bad_request(message: &str) -> ApiError {
    ApiError::Status {
        status: 400,
        message: message.to_string(),
    }
}

/// The moment the sample board was written down: its newest run began two minutes before. The
/// times of the board and of the conversations of its issues count from it, so that a run that
/// goes on has gone on for minutes, whatever the day.
const BOARD_NOW: i64 = 1_797_479_700;

/// The moment this program first read the samples: what their own "now" stands for.
fn first_read() -> i64 {
    static NOW: std::sync::OnceLock<i64> = std::sync::OnceLock::new();
    *NOW.get_or_init(crate::ui::widgets::unix_now)
}

/// The board of the files with what was changed since.
fn board(dir: &Path, changes: &Changes) -> Result<Value, ApiError> {
    let mut board = read(dir, "board.json")?;
    // Before what was changed is put in: that has the times of the real clock.
    move_times(&mut board, first_read() - BOARD_NOW);
    if let Some(issues) = board["issues"].as_array_mut() {
        for issue in issues.iter_mut() {
            if let Some(changed) = changes.issues.get(text(issue, "id")) {
                *issue = changed.clone();
            }
        }
        let new = changes
            .issues
            .iter()
            .filter(|(id, _)| !issues.iter().any(|i| i["id"] == id.as_str()));
        let new: Vec<Value> = new.map(|(_, issue)| issue.clone()).collect();
        issues.extend(new);
    }
    Ok(board)
}

/// The columns of a project's board: as they were saved, else of `columns-<id>.json`, else the
/// default six.
fn columns_of(dir: &Path, changes: &Changes, project: &str) -> Value {
    if let Some(saved) = changes.columns.get(project) {
        return saved.clone();
    }
    let own = read(dir, &format!("columns-{}.json", slug(project))).ok();
    own.map(|mut file| file["columns"].take())
        .filter(Value::is_array)
        .unwrap_or_else(|| json!(default_columns()))
}

/// The list of projects of the files with what was made, changed and removed since. An open one
/// says what lies in its folder.
fn projects(dir: &Path, changes: &Changes) -> Result<Value, ApiError> {
    let mut list = read(dir, "projects.json")?;
    if let Some(projects) = list["projects"].as_array_mut() {
        for project in projects.iter_mut() {
            if let Some(changed) = changes.projects.get(text(project, "id")) {
                *project = changed.clone();
            }
        }
        let new = changes
            .projects
            .iter()
            .filter(|(id, _)| !projects.iter().any(|p| p["id"] == id.as_str()));
        let new: Vec<Value> = new.map(|(_, p)| p.clone()).collect();
        projects.extend(new);
        let field = |project: &Value, key: &str| text(project, key).to_string();
        let mut known: Vec<(String, String)> = projects.iter().map(|p| (field(p, "root"), field(p, "id"))).collect();
        known.sort();
        for project in projects.iter_mut() {
            let (root, id) = (field(project, "root"), field(project, "id"));
            let inside = known.iter().filter(|(of, _)| *of != root && lies_in(of, &root));
            let holds = match project["opened"] == true {
                true => std::iter::once(&id).chain(inside.map(|(_, id)| id)).cloned().collect(),
                false => Vec::new(),
            };
            project["holds"] = json!(holds);
        }
    }
    Ok(list)
}

/// What a folder would be as a project, as far as the samples know it. Whether it is there is not
/// looked at: the folders are invented.
fn look(dir: &Path, changes: &Changes, query: &str) -> Result<Value, ApiError> {
    let root = query_param(query, "root").unwrap_or_default();
    let root = root.trim().trim_end_matches('/');
    if !root.starts_with('/') {
        return Err(bad_request(&format!("`root` must be an absolute path, got {root}")));
    }
    let list = projects(dir, changes)?;
    let there = |p: &&Value| p["missing"] != true;
    let all = || list["projects"].as_array().into_iter().flatten().filter(there);
    let git = || all().filter(|p| p["key_kind"] != "folder");
    let around = git().find(|p| lies_in(root, text(p, "root")));
    let at = around.map_or(root, |p| text(p, "root"));
    let known = all().find(|p| text(p, "root") == at);
    let inside = git().filter(|p| around.is_none() && lies_in(text(p, "root"), at));
    let inside: Vec<Value> = inside
        .map(|p| json!({ "name": base_name(text(p, "root")), "on": text(p, "current_branch") }))
        .collect();
    Ok(json!({
        "root": at, "name": known.map_or_else(|| base_name(at), |p| text(p, "name")), "git": around.is_some(),
        "around": at != root, "wide": false, "inside": inside,
        "services": known.map_or_else(|| json!([]), |p| p["services"].clone()),
        "opened": known.filter(|p| p["opened"] == true).map(|p| p["id"].clone()),
    }))
}

/// The projects somebody removed, without those that an open one holds.
fn removed(dir: &Path, changes: &Changes) -> Result<Vec<String>, ApiError> {
    let list = projects(dir, changes)?;
    let all = list["projects"].as_array().cloned().unwrap_or_default();
    let held = |id: &str| {
        let mut holds = all.iter().filter_map(|p| p["holds"].as_array()).flatten();
        holds.any(|held| held == id)
    };
    let gone = changes
        .projects
        .iter()
        .filter(|(id, p)| p["opened"] == false && !held(id));
    Ok(gone.map(|(id, _)| id.clone()).collect())
}

/// A listed project.
fn project(dir: &Path, changes: &Changes, id: &str) -> Result<Value, ApiError> {
    let list = projects(dir, changes)?;
    let found = list["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["id"] == id);
    found
        .cloned()
        .ok_or_else(|| bad_request(&format!("no such project: {id}")))
}

/// A text field of a JSON object; empty when it is missing or no text.
fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

/// An id as the engine makes them: 16 hex digits.
fn new_id(of: &[&str]) -> String {
    format!("{:016x}", content_hash(of.join("\n").as_bytes()))
}

/// The place behind the last issue of a kind in a project.
fn end_of(board: &Value, project: &str, kind: &str, but: &str) -> f64 {
    let issues = board["issues"].as_array().into_iter().flatten();
    let there = issues.filter(|i| i["project_id"] == project && i["status"] == kind && i["id"] != but);
    there.filter_map(|i| i["position"].as_f64()).fold(0., f64::max) + 1.
}

/// `POST board/columns?project=<id>`, with the engine's checks and words.
fn save_columns(dir: &Path, changes: &mut Changes, project_id: &str, body: &Value) -> Result<Value, ApiError> {
    if project_id.is_empty() {
        return Err(bad_request(
            "`project` is required: columns belong to the board of one project",
        ));
    }
    project(dir, changes, project_id)?;
    let form = || bad_request("`columns` must be a list of columns, each with a name, a kind and a color");
    let given = body["columns"].as_array().ok_or_else(form)?;
    if given.is_empty() || given.len() > 12 {
        let count = given.len();
        return Err(bad_request(&format!(
            "`columns` has {count} columns, a board has between 1 and 12"
        )));
    }
    let before = columns_of(dir, changes, project_id);
    let known = |id: &str| before.as_array().into_iter().flatten().any(|c| c["id"] == id);
    let mut columns: Vec<Value> = Vec::new();
    for (at, column) in given.iter().enumerate() {
        let refuse = |why: String| Err(bad_request(&format!("column {}: {why}", at + 1)));
        if !column.is_object() {
            return Err(form());
        }
        let name = text(column, "name").split_whitespace().collect::<Vec<_>>().join(" ");
        let (kind, id) = (text(column, "kind"), text(column, "id"));
        let color = Some(text(column, "color")).filter(|c| !c.is_empty()).unwrap_or("grey");
        let same = |other: &&Value| text(other, "name").to_lowercase() == name.to_lowercase();
        match name.chars().count() {
            0 => return refuse("`name` is empty, give the column a name".into()),
            n if n > 40 => return refuse(format!("`name` has {n} characters, at most 40 are allowed")),
            _ if columns.iter().any(|other| same(&other)) => {
                let taken = "is taken by another column (capital letters make no difference)";
                return refuse(format!("the name \"{name}\" {taken}"));
            }
            _ => {}
        }
        if !KINDS.contains(&kind) {
            return refuse("`kind` must be backlog, todo, in_progress, hold, done or canceled".into());
        }
        if StatusColor::from_name(color).is_none() {
            return refuse("`color` must be grey, navy, blue, teal, green, amber, red or violet".into());
        }
        if !id.is_empty() && !known(id) {
            return refuse("`id` is not a column of this board, leave it empty for a new column".into());
        }
        if !id.is_empty() && columns.iter().any(|other| other["id"] == id) {
            return refuse("`id` is the one of another column in the list".into());
        }
        let id = match id {
            "" => new_id(&["column", project_id, &name, &changes.columns.len().to_string()]),
            id => id.to_string(),
        };
        columns.push(json!({ "id": id, "name": name, "kind": kind, "color": color }));
    }
    // An issue of a column that is gone stands in the first column of its kind from then on; one
    // whose column is of another kind now has that kind as its status.
    let shown = board(dir, changes)?;
    for issue in shown["issues"].as_array().into_iter().flatten() {
        let own = text(issue, "column");
        if issue["project_id"] != project_id || own.is_empty() {
            continue;
        }
        let mut issue = issue.clone();
        match columns.iter().find(|c| c["id"] == own) {
            Some(column) if column["kind"] == issue["status"] => continue,
            Some(column) => issue["status"] = column["kind"].clone(),
            None => issue["column"] = Value::from(""),
        }
        issue["updated_at"] = Value::from(crate::ui::widgets::unix_now());
        changes.issues.insert(text(&issue, "id").to_string(), issue);
    }
    let columns = Value::from(columns);
    changes.columns.insert(project_id.to_string(), columns.clone());
    Ok(json!({ "columns": columns }))
}

/// The longest detail of a task the engine keeps, in characters.
const DETAIL_MAX: usize = 4_000;

/// An issue of the board as it is shown now.
fn issue_now(dir: &Path, changes: &Changes, id: &str) -> Result<Value, ApiError> {
    let shown = board(dir, changes)?;
    let issue = shown["issues"].as_array().into_iter().flatten().find(|i| i["id"] == id);
    issue.cloned().ok_or_else(|| bad_request("no such issue"))
}

/// The place of the first task that is chosen for the run and not done.
fn next_task(issue: &Value) -> Option<usize> {
    let tasks = issue["tasks"].as_array()?;
    tasks
        .iter()
        .position(|task| task["done"] != true && task["skip"] != true)
}

/// `POST board/issues/<id>/run` with `"queue": true`: the plan is approved. The issue gets a
/// folder of its own and a queue that is on at the first chosen task, and its run goes on. The
/// samples have no model: the run stays as it is until the app quits. Every other run is
/// refused, as every change the samples do not answer.
fn approve(dir: &Path, changes: &mut Changes, id: &str, body: &Value) -> Result<Value, ApiError> {
    if body["queue"] != true || body["mode"] != "work" {
        return Err(read_only());
    }
    let mut issue = issue_now(dir, changes, id)?;
    // Refused in the words of the engine.
    if issue["run"]["state"] == "running" {
        return Err(bad_request(
            "a model already works on this issue, stop that run or wait until it ends",
        ));
    }
    let at = next_task(&issue).ok_or_else(|| {
        bad_request("no chosen task is left to do: choose a task of the plan, or take the mark off one")
    })?;
    let now = crate::ui::widgets::unix_now();
    if !issue["worktree"].as_str().is_some_and(|path| !path.is_empty()) {
        let number = issue["number"].as_i64().unwrap_or(0);
        issue["worktree"] = Value::from(format!("/Users/dev/.argus/worktrees/issue-{number}"));
        let name = slug(text(&issue, "title")).to_lowercase().replace('_', "-");
        issue["branch"] = Value::from(format!("argus/{number}-{name}"));
    }
    issue["queue"] = json!({ "state": "on", "at": at, "why": "" });
    issue["run"] = json!({ "state": "running", "mode": "work", "started_at": now, "error": null, "last": "",
        "use": issue["routes"]["work"]["use"].clone() });
    if matches!(text(&issue, "status"), "backlog" | "todo") {
        (issue["status"], issue["column"]) = (Value::from("in_progress"), Value::from(""));
    }
    issue["updated_at"] = Value::from(now);
    changes.issues.insert(id.to_string(), issue.clone());
    Ok(issue)
}

/// `POST board/issues/<id>/stop`: the run of the issue ends, and a queue that was on is stopped
/// where it stands, as the engine does it when the user stops a task. An issue without a run
/// is answered as it is.
fn stop(dir: &Path, changes: &mut Changes, id: &str) -> Result<Value, ApiError> {
    let mut issue = issue_now(dir, changes, id)?;
    if issue["run"]["state"] != "running" {
        return Ok(issue);
    }
    issue["run"] = json!({ "state": "idle", "mode": null, "started_at": 0, "error": null, "last": null, "use": null });
    if issue["queue"]["state"] == "on" {
        issue["queue"]["state"] = Value::from("stopped");
    }
    issue["updated_at"] = Value::from(crate::ui::widgets::unix_now());
    changes.issues.insert(id.to_string(), issue.clone());
    Ok(issue)
}

/// `POST board/issues/<id>/refine`: a model is asked to rewrite one task after the user's
/// ideas. The answer says that it runs; the proposal comes with the conversation. As in the
/// engine, the ideas may be empty, a place the plan does not have is refused, and so is a
/// second refine while the first one is still written.
fn refine(dir: &Path, changes: &mut Changes, id: &str, body: &Value) -> Result<Value, ApiError> {
    let issue = issue_now(dir, changes, id)?;
    let tasks = issue["tasks"].as_array().map_or(0, Vec::len);
    let at = body["task"]
        .as_u64()
        .ok_or_else(|| bad_request("`task` must be the place of a task in the list, counted from 0"))?;
    if at as usize >= tasks {
        return Err(bad_request(&format!(
            "the plan of this issue has no task {}, it has {tasks}",
            at + 1
        )));
    }
    if changes
        .refines
        .get(id)
        .is_some_and(|(refine, _)| refine["state"] == "running")
    {
        return Err(bad_request(
            "a model rewrites a task of this issue already, wait for it or drop that",
        ));
    }
    let by = read(dir, &format!("issue-refine-{}.json", slug(id)))
        .ok()
        .and_then(|sample| sample["by"].as_str().map(str::to_string));
    let running = json!({ "task": at, "state": "running", "title": "", "files": [], "detail": "", "error": null,
        "by": by.unwrap_or_else(|| "codex".into()) });
    changes.refines.insert(id.to_string(), (running.clone(), 0));
    Ok(running)
}

/// How many answers of the conversation a proposal is still "written" for: long enough to be
/// seen, with the conversation asked for every 800 ms.
const REFINE_ANSWERS: u32 = 2;

/// What a refine of the samples ends as: failed when `issue-refine-<id>.json` has an `error`;
/// else the proposal of that file for the task; else the task with a few words more, so that
/// title, files and detail all differ from it.
fn refined(dir: &Path, issue: &Value, running: &Value) -> Value {
    let mut end = running.clone();
    let sample = read(dir, &format!("issue-refine-{}.json", slug(text(issue, "id")))).unwrap_or_default();
    if let Some(error) = sample["error"].as_str() {
        (end["state"], end["error"]) = (Value::from("failed"), Value::from(error));
        return end;
    }
    let proposals = sample["proposals"].as_array().into_iter().flatten();
    let own = proposals
        .into_iter()
        .find(|proposal| proposal["task"] == running["task"]);
    let task = &issue["tasks"][running["task"].as_u64().unwrap_or(0) as usize];
    let proposal = own.cloned().unwrap_or_else(|| {
        let mut files = task["files"].as_array().cloned().unwrap_or_default();
        files.push(Value::from("docs/notes.md"));
        json!({
            "title": format!("{}, step by step", text(task, "title")),
            "files": files,
            "detail": format!("{}\nCheck: the notes say what was done.", text(task, "detail")).trim(),
        })
    });
    end["state"] = Value::from("done");
    for key in ["title", "files", "detail"] {
        end[key] = proposal[key].clone();
    }
    end
}

/// What the conversation of an issue says of its refine, and what it will say next time.
fn refine_now(dir: &Path, changes: &mut Changes, issue: &Value) -> Option<Value> {
    let (refine, answers) = changes.refines.get_mut(text(issue, "id"))?;
    if refine["state"] == "running" {
        *answers += 1;
        if *answers > REFINE_ANSWERS {
            *refine = refined(dir, issue, refine);
        }
    }
    Some(refine.clone())
}

/// The fields of a request that an issue takes as they are.
const ISSUE_FIELDS: [&str; 9] = [
    "title", "body", "position", "contexts", "branch", "worktree", "plan", "use", "service",
];

/// Puts the fields of `body` into `issue` as the engine does: a column brings its kind as the
/// status, a status alone takes the issue out of its column, and a move without a place puts it
/// behind the others of its kind.
fn set_issue(dir: &Path, changes: &Changes, issue: &mut Value, body: &Value) -> Result<(), ApiError> {
    let project_id = text(issue, "project_id").to_string();
    for key in ISSUE_FIELDS {
        if let Some(value) = body.get(key) {
            issue[key] = value.clone();
        }
    }
    if text(issue, "title").trim().is_empty() {
        return Err(bad_request("`title` is empty, give it a name"));
    }
    if let Some(tasks) = body.get("tasks") {
        let wrong = || bad_request("`tasks` must be a list of tasks, each with a title");
        let mut list = Vec::new();
        for (at, task) in tasks.as_array().ok_or_else(wrong)?.iter().enumerate() {
            let title = task["title"].as_str().ok_or_else(wrong)?.trim();
            if title.is_empty() {
                let n = at + 1;
                return Err(bad_request(&format!("task {n}: `title` is empty, say what is to do")));
            }
            let files = task.get("files").filter(|files| files.is_array()).cloned();
            let (files, done) = (
                files.unwrap_or_else(|| json!([])),
                task["done"].as_bool().unwrap_or(false),
            );
            let mut kept = json!({ "title": title, "files": files, "done": done });
            // What to do, and whether it is left out of the run: written only when set.
            if let Some(detail) = task["detail"].as_str().map(str::trim).filter(|d| !d.is_empty()) {
                kept["detail"] = Value::from(detail.chars().take(DETAIL_MAX).collect::<String>());
            }
            if task["skip"] == true {
                kept["skip"] = Value::from(true);
            }
            list.push(kept);
        }
        issue["tasks"] = Value::from(list);
    }
    let (before, was_in) = (text(issue, "status").to_string(), text(issue, "column").to_string());
    match (body["column"].as_str().filter(|id| !id.is_empty()), body.get("status")) {
        (Some(id), _) => {
            let columns = columns_of(dir, changes, &project_id);
            let column = columns.as_array().into_iter().flatten().find(|c| c["id"] == id);
            let column = column.ok_or_else(|| bad_request(&format!("no such column: {id}")))?;
            (issue["column"], issue["status"]) = (Value::from(id), column["kind"].clone());
        }
        (None, Some(status)) => {
            let kind = status.as_str().filter(|kind| KINDS.contains(kind));
            let kind =
                kind.ok_or_else(|| bad_request("`status` must be backlog, todo, in_progress, hold, done or canceled"))?;
            (issue["column"], issue["status"]) = (Value::from(""), Value::from(kind));
        }
        (None, None) if body.get("column").is_some() => issue["column"] = Value::from(""),
        (None, None) => {}
    }
    let moved = before != text(issue, "status") || was_in != text(issue, "column");
    if moved && body.get("position").is_none() {
        let shown = board(dir, changes)?;
        issue["position"] = Value::from(end_of(&shown, &project_id, text(issue, "status"), text(issue, "id")));
    }
    issue["updated_at"] = Value::from(crate::ui::widgets::unix_now());
    Ok(())
}

/// `POST board/issues`: a new issue with every key the engine gives one.
fn create_issue(dir: &Path, changes: &mut Changes, body: &Value) -> Result<Value, ApiError> {
    let project_id = text(body, "project_id");
    project(dir, changes, project_id)?;
    if body["title"].as_str().is_none() {
        return Err(bad_request("`title` is required, give it a name"));
    }
    let shown = board(dir, changes)?;
    let of_project = || {
        shown["issues"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|i| i["project_id"] == project_id)
    };
    let number = of_project().filter_map(|i| i["number"].as_i64()).max().unwrap_or(0) + 1;
    // The models that would do its work: those of its neighbours.
    let routes = of_project()
        .next()
        .map(|i| i["routes"].clone())
        .unwrap_or_else(|| json!({}));
    let now = crate::ui::widgets::unix_now();
    let mut issue = json!({
        "id": new_id(&["issue", project_id, &number.to_string()]), "project_id": project_id, "number": number,
        "title": "", "body": "", "status": "", "position": 0.0, "contexts": [], "branch": null, "worktree": null,
        "session_id": null, "plan": "", "created_at": now, "updated_at": now,
        "run": { "state": "idle", "mode": null, "use": null, "started_at": 0, "error": null, "last": "" },
        "use": null, "routes": routes, "column": "", "service": "", "tasks": [], "repository": "",
    });
    let mut body = body.clone();
    if body.get("status").is_none() && body["column"].as_str().is_none_or(str::is_empty) {
        body["status"] = Value::from(KINDS[0]);
    }
    set_issue(dir, changes, &mut issue, &body)?;
    changes.issues.insert(text(&issue, "id").to_string(), issue.clone());
    Ok(issue)
}

/// `POST board/issues/<id>`.
fn update_issue(dir: &Path, changes: &mut Changes, id: &str, body: &Value) -> Result<Value, ApiError> {
    let shown = board(dir, changes)?;
    let issue = shown["issues"].as_array().into_iter().flatten().find(|i| i["id"] == id);
    let mut issue = issue.cloned().ok_or_else(|| bad_request("no such issue"))?;
    set_issue(dir, changes, &mut issue, body)?;
    changes.issues.insert(id.to_string(), issue.clone());
    Ok(issue)
}

/// The name a project has when the user gave it none: the name of its file, else its folder's.
fn found_name(dir: &Path, project: &Value) -> String {
    let files = read(dir, "projects.json").unwrap_or_default();
    let file = files["projects"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|p| p["id"] == project["id"]);
    let named = file.map(|p| text(p, "name")).filter(|name| !name.is_empty());
    named.unwrap_or_else(|| base_name(text(project, "root"))).to_string()
}

/// A name of a request as the engine keeps it: one line of at most `max` characters; `None`:
/// the key is not there.
fn name_in(body: &Value, max: usize) -> Result<Option<String>, ApiError> {
    let name = match body.get("name") {
        None => return Ok(None),
        Some(Value::Null) => String::new(),
        Some(Value::String(name)) => name.split_whitespace().collect::<Vec<_>>().join(" "),
        Some(_) => return Err(bad_request("`name` must be a text")),
    };
    match name.chars().count() {
        n if n > max => Err(bad_request(&format!(
            "`name` has {n} characters, at most {max} are allowed"
        ))),
        _ => Ok(Some(name)),
    }
}

/// `POST projects`: the project of a folder. Whether the folder is there is not looked at: the
/// folders of the samples are invented.
fn make_project(dir: &Path, changes: &mut Changes, body: &Value) -> Result<Value, ApiError> {
    let root = match body.get("root") {
        Some(Value::String(root)) if !root.trim().is_empty() => root.trim().trim_end_matches('/'),
        None | Some(Value::Null | Value::String(_)) => {
            return Err(bad_request(
                "`root` is required: the folder of the project, as an absolute path",
            ));
        }
        Some(_) => return Err(bad_request("`root` must be a text")),
    };
    let name = name_in(body, 80)?.filter(|name| !name.is_empty());
    if !root.starts_with('/') {
        return Err(bad_request(&format!("`root` must be an absolute path, got {root}")));
    }
    // The project that has this folder already, also one that was removed: its issues are back.
    let files = read(dir, "projects.json").unwrap_or_default();
    let files = files["projects"].as_array().into_iter().flatten();
    let listed = projects(dir, changes)?;
    let listed = listed["projects"].as_array().into_iter().flatten();
    let mut project = match listed.chain(files).find(|p| p["root"] == root) {
        Some(known) => known.clone(),
        None => json!({
            "id": new_id(&["project", root]), "name": base_name(root), "root": root, "key_kind": "folder",
            "missing": false, "remote_url": null, "default_branch": null, "current_branch": null, "sessions": 0,
            "running": 0, "waiting": 0, "worktrees": 0, "dirty_worktrees": 0, "last_activity": 0, "state": "idle",
            "graph": null, "services": [], "made": true,
        }),
    };
    (project["made"], project["opened"]) = (Value::from(true), Value::from(true));
    if let Some(name) = name {
        project["name"] = Value::from(name);
    }
    let id = text(&project, "id").to_string();
    changes.projects.insert(id.clone(), project);
    Ok(json!({ "project": self::project(dir, changes, &id)? }))
}

/// `POST projects/<id>`: a name, the services, or another folder.
fn set_project(dir: &Path, changes: &mut Changes, id: &str, body: &Value) -> Result<Value, ApiError> {
    if !body.is_object() {
        return Err(bad_request(
            "the request needs a JSON object with `name`, `services` or `root`",
        ));
    }
    if ["name", "services", "root"].iter().all(|key| body.get(key).is_none()) {
        return Err(bad_request(
            "give `name`, `services` or `root`: nothing else of a project can be set",
        ));
    }
    let mut project = project(dir, changes, id)?;
    if body.get("root").is_some() {
        let root = text(body, "root").trim().trim_end_matches('/');
        if !root.starts_with('/') {
            return Err(bad_request(&format!("`root` must be an absolute path, got {root}")));
        }
        let listed = projects(dir, changes)?;
        let mut listed = listed["projects"].as_array().into_iter().flatten();
        if let Some(other) = listed.find(|p| p["root"] == root && p["id"] != id) {
            let name = text(other, "name");
            return Err(bad_request(&format!("the project {name} has this folder already")));
        }
        (project["root"], project["missing"]) = (Value::from(root), Value::from(false));
    }
    if let Some(name) = name_in(body, 80)? {
        project["name"] = Value::from(match name.is_empty() {
            true => found_name(dir, &project),
            false => name,
        });
    }
    match body.get("services") {
        None => {}
        // Found again: those of the file.
        Some(Value::Null) => {
            let files = read(dir, "projects.json").unwrap_or_default();
            let file = files["projects"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|p| p["id"] == id);
            project["services"] = file
                .map(|p| p["services"].clone())
                .filter(Value::is_array)
                .unwrap_or_else(|| json!([]));
        }
        Some(list) => {
            let form = "`services` must be a list of services, each with a `path`, or null to find them again";
            let mut services: Vec<Value> = Vec::new();
            for (at, service) in list.as_array().ok_or_else(|| bad_request(form))?.iter().enumerate() {
                let refuse = |why: String| Err(bad_request(&format!("service {}: {why}", at + 1)));
                let path = text(service, "path").trim_start_matches("./").trim_end_matches('/');
                let inside = !path.is_empty()
                    && !path.starts_with('/')
                    && path.split('/').all(|part| !matches!(part, "" | "." | ".."));
                if !service.is_object() {
                    return Err(bad_request(form));
                }
                if !inside {
                    return refuse("`path` must be a folder inside the project, relative to its root".into());
                }
                if services.iter().any(|other| other["path"] == path) {
                    return refuse(format!("the folder {path} is listed twice"));
                }
                let name = Some(text(service, "name").trim()).filter(|name| !name.is_empty());
                services.push(json!({ "name": name.unwrap_or_else(|| base_name(path)), "path": path }));
            }
            project["services"] = Value::from(services);
        }
    }
    changes.projects.insert(id.to_string(), project);
    Ok(json!({ "project": self::project(dir, changes, id)? }))
}

/// `DELETE projects/<id>`: it is no open project any more. Its folder, its name and its issues
/// stay as they are, and are there again when it is opened again.
fn remove_project(dir: &Path, changes: &mut Changes, id: &str) -> Result<Value, ApiError> {
    let mut project = project(dir, changes, id)?;
    project["opened"] = Value::from(false);
    changes.projects.insert(id.to_string(), project);
    Ok(json!({ "removed": true, "listed": false }))
}

/// What a change answers, and keeps of it in `changes`.
pub fn change_in(dir: &Path, changes: &mut Changes, method: &str, path: &str, body: &Value) -> Result<Value, ApiError> {
    let (route, query) = path.split_once('?').unwrap_or((path, ""));
    let segments: Vec<String> = route.split('/').map(percent_decode).collect();
    let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
    match (method, segments.as_slice()) {
        ("POST", ["board", "columns"]) => {
            let project = query_param(query, "project").unwrap_or_default();
            save_columns(dir, changes, &project, body)
        }
        ("POST", ["board", "issues"]) => create_issue(dir, changes, body),
        ("POST", ["board", "issues", id]) => update_issue(dir, changes, id, body),
        ("POST", ["board", "issues", id, "run"]) => approve(dir, changes, id, body),
        ("POST", ["board", "issues", id, "place"]) => take_place(dir, changes, id, body),
        ("POST", ["board", "issues", id, "stop"]) => stop(dir, changes, id),
        ("POST", ["board", "issues", id, "refine"]) => refine(dir, changes, id, body),
        ("DELETE", ["board", "issues", id, "refine"]) => {
            issue_now(dir, changes, id)?;
            // As the engine answers it, also when there was none to drop.
            changes.refines.remove(*id);
            Ok(json!({ "deleted": true }))
        }
        ("POST", ["team", ..]) => team_samples::change(
            &|name| read(dir, name),
            &mut changes.team,
            &segments,
            body,
            first_read(),
        ),
        ("POST", ["projects"]) => make_project(dir, changes, body),
        ("POST", ["projects", id]) => set_project(dir, changes, id, body),
        ("DELETE", ["projects", id]) => remove_project(dir, changes, id),
        _ => Err(read_only()),
    }
}

/// Where the work on an issue will be done, as its project in the samples says:
/// `issue-place-<id>.json` while nothing was changed about it, if there is one.
fn place(dir: &Path, changes: &Changes, id: &str) -> Result<Value, ApiError> {
    let issue = issue_now(dir, changes, id)?;
    let project = text(&issue, "project_id");
    if !changes.projects.contains_key(project)
        && let Ok(place) = read(dir, &format!("issue-place-{}.json", slug(id)))
    {
        return Ok(place);
    }
    let projects = projects(dir, changes)?;
    let all = || projects["projects"].as_array().into_iter().flatten();
    let named = |id: &str| all().find(|p| p["id"] == id);
    let Some(project) = named(text(&issue, "repository")).or_else(|| named(project)) else {
        return Ok(json!({ "state": "gone", "root": null, "inside": [], "set_up": false }));
    };
    let is_git = |p: &&Value| p["key_kind"] == "git";
    // The repositories of a folder, and the only one of them that can be meant.
    let root = text(project, "root");
    let inside = || all().filter(|p| !is_git(&project) && is_git(p) && lies_in(text(p, "root"), root));
    let about = format!("{root}/{}", text(&issue, "service"));
    let takes = match inside().count() {
        1 => inside().next(),
        _ => inside().find(|p| lies_in(&about, text(p, "root"))),
    };
    let work = Some(project).filter(is_git).or(takes);
    let words = text(&issue, "title").to_lowercase();
    let words: Vec<&str> = words.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    let words: Vec<&str> = words.into_iter().filter(|word| !word.is_empty()).take(6).collect();
    let branch = format!("argus/{}-{}", issue["number"], words.join("-"));
    let rows = inside()
        .map(|p| json!({ "name": base_name(text(p, "root")), "root": p["root"], "on": text(p, "current_branch") }));
    Ok(json!({
        "state": if is_git(&project) { "ready" } else { "folder" },
        "root": project["root"],
        "on": if is_git(&project) { text(project, "current_branch") } else { "" },
        "why": "", "inside": rows.collect::<Vec<_>>(), "takes": takes.map_or("", |p| base_name(text(p, "root"))),
        "set_up": !is_git(&project) && inside().next().is_none(),
        "branch": if work.is_some() { branch.as_str() } else { "" },
        "from": if work.is_some() { "main" } else { "" },
    }))
}

/// `POST board/issues/<id>/place`: the folder of the project becomes a repository, or the work
/// goes to another folder: one in the folder of the project is noted with the issue, and for
/// one elsewhere the issue goes to the project of that folder.
fn take_place(dir: &Path, changes: &mut Changes, id: &str, body: &Value) -> Result<Value, ApiError> {
    let mut issue = issue_now(dir, changes, id)?;
    let projects = projects(dir, changes)?;
    let mut listed = projects["projects"].as_array().into_iter().flatten();
    let project = listed.clone().find(|p| p["id"] == issue["project_id"]);
    let root = text(body, "root");
    let text = if text(body, "do") == "init" {
        let mut project = project.cloned().ok_or_else(|| not_found("this project"))?;
        (project["key_kind"], project["current_branch"]) = (json!("git"), json!("main"));
        let said = format!("{} is a git repository now.", text(&project, "name"));
        changes.projects.insert(text(&project, "id").to_string(), project);
        said
    } else if let Some(inside) = listed.find(|p| {
        let folder = project.filter(|own| own["key_kind"] == "folder" && own["id"] != p["id"]);
        p["root"] == root && folder.is_some_and(|own| lies_in(root, text(own, "root")))
    }) {
        issue["repository"] = inside["id"].clone();
        changes.issues.insert(id.to_string(), issue.clone());
        format!("The work on this issue is in {} now.", text(inside, "name"))
    } else {
        let made = make_project(dir, changes, &json!({ "root": root }))?;
        issue["project_id"] = made["project"]["id"].clone();
        changes.issues.insert(id.to_string(), issue.clone());
        format!("This issue is in {} now.", text(&made["project"], "name"))
    };
    Ok(json!({ "issue": issue, "text": text }))
}

fn read(dir: &Path, name: &str) -> Result<Value, ApiError> {
    let bytes = std::fs::read(dir.join(name))
        .or_else(|_| std::fs::read(default_dir().join(name)))
        .map_err(|_| not_found(name))?;
    serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(format!("{name}: {e}")))
}

/// A file of the chats. `refused` in it stands for an answer that is an error. The times count from
/// `now` in the file, so that a chat at work has just begun; a picture lies next to the file.
fn read_chats(dir: &Path, name: &str) -> Result<Value, ApiError> {
    let mut answer = read(dir, name)?;
    if let Some(refused) = answer.get("refused") {
        return Err(ApiError::Status {
            status: refused["status"].as_u64().unwrap_or(500) as u16,
            message: refused["error"].as_str().unwrap_or_default().to_string(),
        });
    }
    let now = first_read();
    let later = now - answer["now"].as_i64().unwrap_or(now);
    move_times(&mut answer, later);
    Ok(answer)
}

fn move_times(value: &mut Value, later: i64) {
    match value {
        Value::Array(values) => values.iter_mut().for_each(|value| move_times(value, later)),
        Value::Object(fields) => {
            for (key, value) in fields {
                match (key.as_str(), value.as_i64().filter(|at| *at > 0)) {
                    ("started_at" | "updated_at", Some(at)) => *value = Value::from(at + later),
                    ("at", Some(at)) => *value = Value::from(at + later * 1000),
                    // The `at` of a queue is the place of a task, no moment.
                    ("queue", _) => {}
                    ("images", _) => {
                        for image in value.as_array_mut().into_iter().flatten() {
                            let file = default_dir().join(image.as_str().unwrap_or_default());
                            *image = Value::from(file.to_string_lossy());
                        }
                    }
                    _ => move_times(value, later),
                }
            }
        }
        _ => {}
    }
}

/// How many chats one answer has.
const CHATS: usize = 12;

/// The chats a query asks for, newest first.
fn chat_threads(dir: &Path, query: &str) -> Result<Value, ApiError> {
    let mut answer = read_chats(dir, "chat-threads.json")?;
    let param = |key: &str| query_param(query, key).unwrap_or_default();
    let (project, search) = (param("project"), param("search").to_lowercase());
    let archived = param("archived") == "1";
    let says = |chat: &Value, key: &str| chat[key].as_str().unwrap_or_default().to_lowercase().contains(&search);
    let mut chats = answer["threads"].take().as_array().cloned().unwrap_or_default();
    chats.retain(|chat| {
        chat["archived"].as_bool().unwrap_or(false) == archived
            && (project.is_empty() || project.split(',').any(|id| chat["project_id"] == id))
            && (says(chat, "title") || says(chat, "last"))
    });
    chats.sort_by_key(|chat| std::cmp::Reverse(chat["updated_at"].as_i64()));
    let from = param("cursor").parse().unwrap_or(0);
    let next = (chats.len() > from + CHATS).then(|| (from + CHATS).to_string());
    let chats: Vec<Value> = chats.into_iter().skip(from).take(CHATS).collect();
    Ok(serde_json::json!({ "threads": chats, "next": next, "error": answer["error"] }))
}

fn read_or(dir: &Path, name: &str, fallback: &str) -> Result<Value, ApiError> {
    read(dir, name).or_else(|_| read(dir, fallback))
}

fn encode(value: &Value) -> Result<Vec<u8>, ApiError> {
    serde_json::to_vec(value).map_err(|e| ApiError::Decode(e.to_string()))
}

/// `%XX` decoding of one query value (`+` is left alone: the client encodes spaces as `%20`).
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(hi * 16 + lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// The file-name form of a path: every non-alphanumeric character becomes `_`.
pub fn slug(path: &str) -> String {
    path.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
        .collect()
}

/// Keeps the entries of `list` behind `after` of the query, as the daemon does.
fn only_after(answer: &mut Value, list: &str, query: &str) {
    if let Some(after) = query_param(query, "after").and_then(|a| a.parse::<i64>().ok())
        && let Some(entries) = answer.get_mut(list).and_then(Value::as_array_mut)
    {
        entries.retain(|e| e.get("seq").and_then(Value::as_i64).is_some_and(|seq| seq > after));
    }
}

fn base_name(path: &str) -> &str {
    path.trim_end_matches('/').rsplit('/').next().unwrap_or(path)
}

fn query_param(query: &str, key: &str) -> Option<String> {
    query
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .find(|(k, _)| *k == key)
        .map(|(_, v)| percent_decode(v))
}

/// [`get_bytes`] against an explicit folder (tests), with what the app changed since it started.
pub fn get_bytes_in(dir: &Path, path: &str) -> Result<Vec<u8>, ApiError> {
    answer_in(dir, &mut changes(), path)
}

/// The answer of a path from the files of `dir` and what `changes` holds on top of them.
pub fn answer_in(dir: &Path, changes: &mut Changes, path: &str) -> Result<Vec<u8>, ApiError> {
    let (route, query) = path.split_once('?').unwrap_or((path, ""));
    let segments: Vec<String> = route.split('/').map(percent_decode).collect();
    let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
    match segments.as_slice() {
        ["projects"] => encode(&projects(dir, changes)?),
        ["projects", "look"] => encode(&look(dir, changes, query)?),
        ["projects", id] => {
            let Ok(project) = project(dir, changes, id) else {
                return Err(not_found(&format!("project-{id}.json")));
            };
            let nothing = || json!({ "sessions": [], "worktrees": [], "branches": [] });
            let of = |id: &str| read(dir, &format!("project-{id}.json")).unwrap_or_else(|_| nothing());
            let mut detail = of(id);
            // An open one has the sessions of what lies in its folder as well.
            let held = project["holds"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str);
            let mut sessions: Vec<Value> = Vec::new();
            for of_id in std::iter::once(*id).chain(held.filter(|held| held != id)) {
                for mut session in of(of_id)["sessions"].as_array().cloned().unwrap_or_default() {
                    session["project_id"] = Value::from(of_id);
                    sessions.push(session);
                }
            }
            if project["holds"].as_array().is_some_and(|holds| holds.len() > 1) {
                sessions.sort_by_key(|s| std::cmp::Reverse(s["updated_at"].as_i64()));
            }
            detail["sessions"] = Value::from(sessions);
            detail["project"] = project;
            if query_param(query, "background").as_deref() != Some("1")
                && let Some(sessions) = detail.get_mut("sessions").and_then(Value::as_array_mut)
            {
                sessions.retain(|s| !s.get("background").and_then(Value::as_bool).unwrap_or(false));
            }
            encode(&detail)
        }
        ["sessions"] => {
            let projects = projects(dir, changes)?;
            let mut all: Vec<Value> = Vec::new();
            for project in projects["projects"].as_array().into_iter().flatten() {
                // A project the user made has no file: no sessions.
                let Ok(detail) = read(dir, &format!("project-{}.json", text(project, "id"))) else {
                    continue;
                };
                for session in detail["sessions"].as_array().into_iter().flatten() {
                    if session["background"] != true {
                        let mut session = session.clone();
                        session["project_id"] = project["id"].clone();
                        session["project"] = project["name"].clone();
                        all.push(session);
                    }
                }
            }
            all.sort_by_key(|s| std::cmp::Reverse(s["updated_at"].as_i64()));
            encode(&serde_json::json!({ "at": 0, "total": all.len(), "sessions": all }))
        }
        ["projects", id, "commits"] => {
            let mut commits = read(dir, &format!("commits-{id}.json"))?;
            let limit = query_param(query, "limit").and_then(|l| l.parse::<usize>().ok());
            if let (Some(limit), Some(list)) = (limit, commits.get_mut("commits").and_then(Value::as_array_mut)) {
                list.truncate(limit);
            }
            encode(&commits)
        }
        ["projects", id, "git"] => {
            let worktree = query_param(query, "worktree").ok_or_else(|| bad_request("`worktree` is required"))?;
            let mut state = read(dir, &format!("git-{id}-{}.json", worktree_key(dir, id, &worktree)))
                .map_err(|_| bad_request("worktree is not one of the project's worktrees"))?;
            if query_param(query, "pr").as_deref() != Some("1") {
                state["pr"] = Value::Null;
            }
            encode(&state)
        }
        ["sessions", id, "trace"] => {
            let mut trace = read_or(dir, &format!("trace-{id}.json"), "trace-default.json")?;
            trace["id"] = Value::from(*id);
            only_after(&mut trace, "events", query);
            encode(&trace)
        }
        ["projects", id, "review"] => {
            let worktree = query_param(query, "worktree").ok_or_else(|| bad_request("`worktree` is required"))?;
            let review = read(dir, &format!("review-{id}-{}.json", worktree_key(dir, id, &worktree)))
                .map_err(|_| bad_request("worktree is not one of the project's worktrees"))?;
            encode(&review)
        }
        ["projects", id, "review", "diff"] => {
            let worktree = query_param(query, "worktree").ok_or_else(|| bad_request("`worktree` is required"))?;
            let file = query_param(query, "path").ok_or_else(|| bad_request("`path` is required"))?;
            let name = format!("diff-{id}-{}-{}.json", worktree_key(dir, id, &worktree), slug(&file));
            let mut diff = read_or(dir, &name, "diff-default.json")?;
            diff["path"] = Value::from(file);
            encode(&diff)
        }
        ["chat"] => {
            let mut status = read_chats(dir, "chat.json")?;
            let all = read_chats(dir, "chat-threads.json").unwrap_or_default();
            let open = status["open"].take();
            let is_open = |chat: &&Value| open.as_array().is_some_and(|open| open.contains(&chat["id"]));
            let chats: Vec<Value> = all["threads"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(is_open)
                .cloned()
                .collect();
            status["threads"] = Value::from(chats);
            encode(&status)
        }
        ["chat", "threads"] => encode(&chat_threads(dir, query)?),
        ["chat", id] => {
            let all = read_chats(dir, "chat-threads.json")?;
            let chat = all["threads"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|chat| chat["id"] == *id);
            let chat = chat.ok_or_else(|| not_found("this chat"))?;
            let mut detail = match read_chats(dir, &format!("chat-{}.json", slug(id))) {
                Err(ApiError::Status { status: 404, .. }) => {
                    serde_json::json!({ "epoch": "e1", "items": [], "rev": 0 })
                }
                detail => detail?,
            };
            detail["thread"] = chat.clone();
            let after = query_param(query, "after").and_then(|after| after.parse::<i64>().ok());
            if let Some(after) = after.filter(|_| query_param(query, "epoch").as_deref() == detail["epoch"].as_str())
                && let Some(items) = detail["items"].as_array_mut()
            {
                items.retain(|item| item["rev"].as_i64().is_some_and(|rev| rev > after));
            }
            encode(&detail)
        }
        [name @ ("live" | "reviews" | "providers" | "local-models" | "skills")] => {
            encode(&read(dir, &format!("{name}.json"))?)
        }
        ["local-models", "found"] => encode(&read(dir, "local-models-found.json")?),
        ["board"] => {
            let mut board = board(dir, changes)?;
            let project = query_param(query, "project").filter(|id| !id.is_empty());
            // What was noted for a project that was removed is not among that of all of them.
            let removed = removed(dir, changes)?;
            for list in ["issues", "contexts"] {
                if let Some(list) = board[list].as_array_mut() {
                    list.retain(|row| match &project {
                        Some(project) => row["project_id"] == project.as_str(),
                        None => !removed.iter().any(|id| row["project_id"] == id.as_str()),
                    });
                }
            }
            board["columns"] = match &project {
                Some(project) => columns_of(dir, changes, project),
                None => json!(default_columns()),
            };
            encode(&board)
        }
        ["board", "issues", id, "place"] => encode(&place(dir, changes, id)?),
        ["board", "issues", id, "after"] => {
            let board = board(dir, changes)?;
            let issue = board["issues"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|i| i["id"] == *id);
            let issue = issue.ok_or_else(|| ApiError::Status {
                status: 404,
                message: "no such issue".into(),
            })?;
            if query_param(query, "remote").as_deref() == Some("1") {
                changes.asked.insert(id.to_string());
            }
            let base = if issue["worktree"].is_string() { "main" } else { "" };
            let nothing = || {
                json!({ "changes": null, "base": base, "conflicts": null, "pull_request": null, "review": null,
                        "profile": null })
            };
            let mut after = read(dir, &format!("issue-after-{}.json", slug(id))).unwrap_or_else(|_| nothing());
            // GitHub is asked only with `remote=1`; after that the engine remembers what it found.
            if !changes.asked.contains(*id) {
                after["pull_request"] = Value::Null;
            }
            encode(&after)
        }
        ["reviewer"] => {
            let project = query_param(query, "project").unwrap_or_default();
            let own = format!("reviewer-{}.json", slug(&project));
            encode(&read_or(dir, &own, "reviewer.json")?)
        }
        ["schema"] => {
            let folder = query_param(query, "repo").ok_or_else(|| bad_request("`repo` is required"))?;
            let known = read(dir, &format!("schema-{}.json", base_name(&folder)));
            encode(&known.unwrap_or_else(|_| serde_json::json!({ "databases": [], "uses": [], "fresh": true })))
        }
        ["profiles"] => {
            let folder = query_param(query, "repo").ok_or_else(|| bad_request("`repo` is required"))?;
            let list = read(dir, &format!("profiles-{}.json", base_name(&folder)));
            encode(&list.unwrap_or_else(|_| serde_json::json!({ "kept": 20, "profiles": [] })))
        }
        ["profiles", id, what @ ("calls" | "hot")] => encode(&read(dir, &format!("profile-{what}-{}.json", slug(id)))?),
        ["reviewer", "targets"] => encode(&read(dir, "reviewer-targets.json")?),
        ["providers", id, "models"] => encode(&read(dir, &format!("provider-models-{}.json", slug(id)))?),
        ["board", "issues", id, "items"] => {
            let board = board(dir, changes)?;
            let issue = board["issues"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|i| i["id"] == *id);
            let issue = issue.ok_or_else(|| bad_request("no such issue"))?;
            let mut detail = read(dir, &format!("issue-items-{}.json", slug(id)))
                .unwrap_or_else(|_| serde_json::json!({ "items": [] }));
            // What was said has the times of the board.
            move_times(&mut detail, first_read() - BOARD_NOW);
            detail["issue"] = issue.clone();
            if let Some(refine) = refine_now(dir, changes, issue) {
                detail["refine"] = refine;
            }
            only_after(&mut detail, "items", query);
            encode(&detail)
        }
        ["usage", "series"] => {
            let range = query_param(query, "range").unwrap_or_else(|| "7d".into());
            encode(&read(dir, &format!("usage-{}.json", slug(&range)))?)
        }
        ["reviews", id] => {
            let mut review = read(dir, &format!("agent-review-{}.json", slug(id)))?;
            only_after(&mut review, "items", query);
            encode(&review)
        }
        ["reviews", _, "github"] => encode(&read(dir, "agent-review-github.json")?),
        ["team", ..] => {
            let read = |name: &str| read(dir, name);
            encode(&team_samples::answer(
                &read,
                &mut changes.team,
                &segments,
                query,
                first_read(),
            )?)
        }
        _ => Err(bad_request("no such endpoint")),
    }
}

/// The file-name key of a worktree: its `name` in `project-<id>.json` (folder names repeat, e.g.
/// `~/.codex/worktrees/7f3a/<repo>`), else the folder name.
fn worktree_key(dir: &Path, id: &str, worktree: &str) -> String {
    read(dir, &format!("project-{id}.json"))
        .ok()
        .and_then(|detail| {
            detail
                .get("worktrees")?
                .as_array()?
                .iter()
                .find(|w| w.get("path").and_then(Value::as_str) == Some(worktree))?
                .get("name")?
                .as_str()
                .map(str::to_string)
        })
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| base_name(worktree).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::from_value;
    use crate::api::projects::{
        CodexSession as CodexSessionRow, CommitsResponse, FileDiff, LiveResponse, ProjectDetail, ProjectsResponse,
        Review, SessionTrace, SessionsResponse, UsageSeries, commits_path, diff_path, live_path, project_path,
        review_path, sessions_path, trace_path, usage_series_path,
    };
    use crate::api::{board, chat, encode_component, profiles, providers, reviewer, schema};
    use crate::ui::projects::{flame, lanes, tables_text};

    fn fixture_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/projects")
    }

    fn get<T: serde::de::DeserializeOwned + Default>(path: &str) -> T {
        let bytes = get_bytes_in(&fixture_dir(), path).unwrap_or_else(|e| panic!("{path}: {e}"));
        from_value(&serde_json::from_slice::<Value>(&bytes).unwrap())
    }

    /// The answer of a path with the changes of one test.
    fn get_with<T: serde::de::DeserializeOwned + Default>(changes: &mut Changes, path: &str) -> T {
        let bytes = answer_in(&fixture_dir(), changes, path).unwrap_or_else(|e| panic!("{path}: {e}"));
        from_value(&serde_json::from_slice::<Value>(&bytes).unwrap())
    }

    #[test]
    fn a_run_of_the_sample_board_has_gone_on_for_minutes_whatever_the_day() {
        let board: board::BoardResponse = get(board::board_path());
        let now = crate::ui::widgets::unix_now();
        let running: Vec<&board::Issue> = board.issues.iter().filter(|i| i.is_running()).collect();
        assert!(running.len() >= 2, "the samples show runs that go on");
        for issue in running {
            let since = now - issue.run.started_at;
            assert!((60..3600).contains(&since), "#{}: {since} s", issue.number);
            // What is said in it has the same clock: a step that runs began in this run.
            let detail: board::IssueDetail = get(&board::items_path(&issue.id, None));
            for item in detail.items.iter().filter(|item| item.running) {
                let began = item.at / 1000;
                assert!(
                    began >= issue.run.started_at && began <= now,
                    "#{}: {began}",
                    issue.number
                );
            }
        }
        // Nothing of the board is in the future, and what was finished long ago stays long ago.
        assert!(
            board
                .issues
                .iter()
                .all(|i| i.updated_at <= now && i.created_at <= i.updated_at)
        );
        assert_eq!(first_read() - BOARD_NOW, first_read() - 1_797_479_700);
    }

    /// A change as the engine answers it, parsed; an error with its words.
    fn change<T: serde::de::DeserializeOwned + Default>(
        changes: &mut Changes,
        method: &str,
        path: &str,
        body: Value,
    ) -> Result<T, String> {
        let answer = change_in(&fixture_dir(), changes, method, path, &body);
        answer.map(|answer| from_value(&answer)).map_err(|e| e.to_string())
    }

    /// The monorepo with a board of its own columns, and the project the user made.
    const SHOP: &str = "0718293a4b5c6d7e";
    const MADE: &str = "18293a4b5c6d7e8f";

    #[test]
    fn the_samples_of_the_columns_the_services_and_the_tasks_fit_together() {
        use crate::theme::StatusColor;
        use crate::ui::board::data::{cards, shown_in};
        let projects: ProjectsResponse = get("projects");
        let project = |id: &str| projects.projects.iter().find(|p| p.id == id).unwrap();
        let (shop, made) = (project(SHOP), project(MADE));
        assert_eq!(shop.services.len(), 4);
        assert!(!shop.made && shop.key_kind == "git");
        assert!(made.made && made.key_kind == "folder" && !made.has_services());
        assert!(projects.projects.iter().filter(|p| p.made).count() == 2);
        assert!(projects.projects.iter().filter(|p| p.has_services()).count() == 1);
        // A project the user made has no file of its own: nothing of Codex is in it.
        let detail: ProjectDetail = get(&project_path(MADE, false));
        assert_eq!(detail.project, *made);
        assert!(detail.sessions.is_empty() && detail.worktrees.is_empty());

        // The service of a session, in the three places that list sessions.
        let of_shop = |service: &str| service.is_empty() || shop.service(service).is_some();
        let detail: ProjectDetail = get(&project_path(SHOP, false));
        assert!(detail.sessions.iter().all(|s| of_shop(&s.service)));
        assert!(detail.sessions.iter().any(|s| s.service.is_empty()));
        assert_eq!(detail.sessions.iter().filter(|s| !s.service.is_empty()).count(), 3);
        let all: SessionsResponse = get(sessions_path());
        let in_api = |s: &&CodexSessionRow| s.project_id == SHOP && s.service == "apps/api";
        assert_eq!(all.sessions.iter().filter(in_api).count(), 1);
        let live: LiveResponse = get(live_path());
        let working = live.sessions.iter().find(|s| s.project_id.as_deref() == Some(SHOP));
        assert_eq!(working.map(|s| s.service.as_str()), Some("apps/api"));

        // Its board: five columns of its own, two of one kind, and issues that say where they stand.
        let own: board::BoardResponse = get(&board::board_of_path(SHOP));
        let names: Vec<&str> = own.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Ideas", "Ready", "Building", "In review", "Shipped"]);
        assert_eq!(own.columns.iter().filter(|c| c.kind == "in_progress").count(), 2);
        let mut colours: Vec<&str> = own.columns.iter().map(|c| c.color.as_str()).collect();
        assert!(colours.iter().all(|name| StatusColor::from_name(name).is_some()));
        colours.sort_unstable();
        colours.dedup();
        assert!(colours.len() >= 4, "{colours:?}");
        assert!(!own.issues.is_empty() && own.issues.iter().all(|i| i.project_id == SHOP));
        assert!(own.contexts.iter().all(|c| c.project_id == SHOP));
        for issue in &own.issues {
            let column = own.columns.iter().find(|c| c.id == issue.column);
            assert!(
                issue.column.is_empty() || column.is_some_and(|c| c.kind == issue.status),
                "{}",
                issue.id
            );
            assert!(of_shop(&issue.service), "{}", issue.id);
            assert!(board::KINDS.contains(&issue.status.as_str()));
        }
        let shown: Vec<usize> = (0..5)
            .map(|at| cards(&own.issues, &own.columns, at, &crate::scope::Scope::of(SHOP)).len())
            .collect();
        assert_eq!(shown, [2, 2, 3, 1, 1]);
        let issue = |id: &str| own.issues.iter().find(|i| i.id == id).unwrap();
        // One whose queue the engine stopped itself, with the engine's sentence for it.
        let cut_off = issue("iss09shop");
        let queue = cut_off.queue.as_ref().unwrap();
        assert!(queue.can_continue() && !queue.is_failed() && !cut_off.is_running());
        assert_eq!(
            queue.why,
            "Argus was restarted while this task ran. Continue to go on with it."
        );
        assert_eq!((cut_off.next_task(), cut_off.tasks_done()), (Some(1), (1, 3)));
        // One at work with three of seven steps done.
        let working = issue("iss07shop");
        assert!(working.is_running() && working.has_worktree());
        assert_eq!(working.tasks_done(), (3, 7));
        assert_eq!(own.columns[shown_in(&own.columns, working)].name, "Building");
        // One without a plan, one with a plan and no steps, one done.
        assert!(issue("iss03shop").plan.is_empty() && issue("iss03shop").tasks.is_empty());
        assert!(!issue("iss04shop").plan.is_empty() && issue("iss04shop").tasks.is_empty());
        assert_eq!(
            (issue("iss02shop").status.as_str(), issue("iss02shop").tasks_done()),
            ("done", (2, 2))
        );
        // One with no column of its own: the first column of its kind.
        assert!(issue("iss01shop").column.is_empty() && issue("iss01shop").service.is_empty());
        assert_eq!(own.columns[shown_in(&own.columns, issue("iss01shop"))].name, "Ready");

        // Every other board has the six kinds, and so have all projects together.
        let other: board::BoardResponse = get(&board::board_of_path("a1b2c3d4e5f60718"));
        assert_eq!(other.columns, board::default_columns());
        assert!(!other.issues.is_empty() && other.issues.iter().all(|i| i.project_id != SHOP));
        let all: board::BoardResponse = get(board::board_path());
        assert_eq!(all.columns, board::default_columns());
        let folder: board::BoardResponse = get(&board::board_of_path(FOLDER));
        assert_eq!(
            all.issues.len(),
            own.issues.len() + other.issues.len() + folder.issues.len() + 1
        );
    }

    /// The project that is a folder with two repositories in it.
    const FOLDER: &str = "293a4b5c6d7e8f90";
    const API: &str = "b2c3d4e5f6071829";
    const DOCS: &str = "c3d4e5f60718293a";

    #[test]
    fn a_folder_of_the_samples_has_the_repositories_in_it() {
        use crate::api::projects::{FolderLook, look_path};
        let projects: ProjectsResponse = get("projects");
        let known = crate::scope::Known(&projects.projects);
        let names = |all: Vec<&crate::api::projects::Project>| -> Vec<String> {
            all.iter().map(|project| project.name.clone()).collect()
        };
        assert_eq!(
            names(known.open()),
            ["argus-demo", "Field notes", "Payments", "shop-mono"]
        );
        let folder = known.get(FOLDER).unwrap();
        // In the order of their folders.
        assert_eq!(folder.holds, [FOLDER, DOCS, API]);
        assert_eq!(names(known.inside(folder)), ["docs-site", "payments-api"]);
        // What Codex worked in and nobody opened is offered, without what is gone.
        assert_eq!(names(known.to_open()), ["scratch", "ml-notebooks"]);

        // Its sessions and chats are those of its repositories, each with the one it is of.
        let detail: ProjectDetail = get(&project_path(FOLDER, false));
        assert_eq!(detail.sessions.len() as i64, folder.sessions);
        for id in [API, DOCS] {
            let own: ProjectDetail = get(&project_path(id, false));
            let of = detail.sessions.iter().filter(|s| s.project_id == id).count();
            assert!(of > 0 && of == own.sessions.len(), "{id}");
        }
        let list: chat::ThreadsResponse = get(&format!("chat/threads?project={}", folder.holds.join(",")));
        let of = |id: &str| {
            list.threads
                .iter()
                .filter(|chat| chat.project_id.as_deref() == Some(id))
                .count()
        };
        assert!(of(API) > 0 && of(DOCS) > 0 && of(API) + of(DOCS) == list.threads.len());

        // What a folder is, before it is opened.
        let look = |root: &str| -> FolderLook { get(&look_path(root)) };
        let found = look("/Users/dev/src/payments/");
        let inside: Vec<&str> = found.inside.iter().map(|one| one.name.as_str()).collect();
        assert_eq!(inside, ["payments-api", "docs-site"]);
        assert_eq!((found.git, found.opened.as_deref()), (false, Some(FOLDER)));
        let part = look("/Users/dev/src/shop-mono/apps/web");
        assert!(part.git && part.around && part.root == "/Users/dev/src/shop-mono");
        assert_eq!(part.services.len(), 4);
        let other = look("/Users/dev/scratch");
        assert!(!other.git && !other.around && other.inside.is_empty() && other.opened.is_none());
    }

    /// An issue that is worked on in a repository of a folder is on the board of that folder, in
    /// the column of work, whatever part of it is chosen.
    #[test]
    fn what_is_in_progress_is_there_with_each_part_of_its_project() {
        use crate::ui::board::data::cards;
        let projects: ProjectsResponse = get("projects");
        let known = crate::scope::Known(&projects.projects);
        let board: board::BoardResponse = get(board::board_path());
        let shown = |project: Option<&str>, repository: Option<&str>, service: Option<&str>, kind: &str| {
            let scope = known.scope(project, repository, service);
            let columns = board::default_columns();
            let at = columns.iter().position(|column| column.kind == kind).unwrap();
            let ids = cards(&board.issues, &columns, at, &scope);
            ids.iter().map(|issue| issue.id.clone()).collect::<Vec<_>>()
        };
        let works = ["iss03paym"];
        assert_eq!(shown(Some(FOLDER), None, None, "in_progress"), works);
        assert_eq!(shown(Some(FOLDER), Some(API), None, "in_progress"), works);
        assert_eq!(shown(Some(FOLDER), Some(API), Some("src"), "in_progress"), works);
        assert!(shown(Some(FOLDER), Some(DOCS), None, "in_progress").is_empty());
        assert!(shown(None, None, None, "in_progress").contains(&works[0].to_string()));
        // One of the repository itself, from the time when it was a project of its own, and one
        // about the whole folder.
        assert_eq!(shown(Some(FOLDER), None, None, "todo"), ["iss02b2c3", "iss01paym"]);
        assert_eq!(shown(Some(FOLDER), Some(API), None, "todo"), ["iss02b2c3", "iss01paym"]);
        assert_eq!(shown(Some(FOLDER), Some(DOCS), None, "todo"), ["iss01paym"]);
        assert_eq!(shown(Some(FOLDER), Some(DOCS), None, "backlog"), ["iss02paym"]);

        // The place of work is chosen among the repositories, and the issue stays on the board.
        let mut changes = Changes::default();
        let place: board::WorkPlace = get_with(&mut changes, "board/issues/iss01paym/place");
        assert_eq!((place.state.as_str(), place.inside.len()), ("folder", 2));
        assert!(place.takes.is_empty() && !place.set_up);
        let place: board::WorkPlace = get_with(&mut changes, "board/issues/iss02paym/place");
        assert_eq!(place.takes, "docs-site");
        let body = json!({ "do": "use", "root": "/Users/dev/src/payments/docs-site" });
        let placed: board::Placed = change(&mut changes, "POST", "board/issues/iss01paym/place", body).unwrap();
        assert_eq!(placed.text, "The work on this issue is in docs-site now.");
        assert_eq!(
            (placed.issue.project_id.as_str(), placed.issue.repository.as_str()),
            (FOLDER, DOCS)
        );
    }

    #[test]
    fn the_samples_of_what_is_known_after_a_run() {
        let mut changes = Changes::default();
        let reviewed = "iss06shop";
        // GitHub is asked only when the call says so; after that the answer is remembered.
        let local: board::After = get_with(&mut changes, &board::after_path(reviewed, false));
        assert_eq!(local.pull_request, None);
        let asked: board::After = get_with(&mut changes, &board::after_path(reviewed, true));
        let pull = asked.pull_request.clone().expect("a pull request");
        assert!(pull.is_open() && pull.is_blocked());
        let again: board::After = get_with(&mut changes, &board::after_path(reviewed, false));
        assert_eq!(again, asked);
        // Two files in conflict, a review with findings, a recording: each one is there to open.
        assert_eq!(asked.conflicts.as_ref().map(|c| c.files.len()), Some(2));
        assert!(asked.has_changes() && asked.has_conflicts() && asked.has_findings());
        assert_eq!(asked.base, "main");
        let reviews: reviewer::ReviewsResponse = get(reviewer::reviews_path());
        let review = asked.review.as_ref().unwrap();
        let found = reviews.reviews.iter().find(|r| r.id == review.id).expect("the review");
        assert_eq!(found.findings.len() as i64, review.findings);
        assert_eq!(
            (found.project_id.as_str(), found.target.number),
            (SHOP, Some(pull.number))
        );
        let recordings: profiles::ProfilesResponse = get(&profiles::profiles_path("/Users/dev/src/shop-mono"));
        let recording = asked.profile.as_ref().unwrap();
        assert!(
            recordings
                .profiles
                .iter()
                .any(|p| p.id == recording.id && p.title == recording.name)
        );
        // The pull request Repository > Changes shows for that worktree is the same one.
        let own: board::BoardResponse = get(&board::board_of_path(SHOP));
        let issue = own.issues.iter().find(|i| i.id == reviewed).unwrap();
        let git: crate::api::projects::GitState = get(&crate::api::projects::git_path(
            SHOP,
            issue.worktree.as_deref().unwrap(),
            true,
        ));
        assert_eq!(git.pr.map(|pr| pr.number), Some(pull.number));

        // Clean: it merges, and nothing else is there yet.
        let clean: board::After = get_with(&mut changes, &board::after_path("iss05shop", true));
        assert!(clean.has_changes() && !clean.has_conflicts());
        assert!(clean.conflicts.is_some(), "it was checked");
        assert_eq!((clean.pull_request, clean.review, clean.profile), (None, None, None));
        // Nothing is known of the others; an issue without a worktree has no base either.
        let working: board::After = get_with(&mut changes, &board::after_path("iss07shop", false));
        assert_eq!(
            working,
            board::After {
                base: "main".into(),
                ..Default::default()
            }
        );
        let planned: board::After = get_with(&mut changes, &board::after_path("iss04shop", false));
        assert_eq!(planned, board::After::default());
        let unknown = answer_in(&fixture_dir(), &mut changes, &board::after_path("nope", false)).unwrap_err();
        assert!(matches!(unknown, ApiError::Status { status: 404, .. }));
    }

    #[test]
    fn the_columns_of_a_board_are_saved_as_the_engine_saves_them() {
        let mut changes = Changes::default();
        let before: board::BoardResponse = get_with(&mut changes, &board::board_of_path(SHOP));
        let path = board::columns_path(SHOP);
        // A new name, a new column, another order, and "In review" is gone.
        let mut wanted: Vec<board::Column> = before
            .columns
            .iter()
            .filter(|c| c.name != "In review")
            .cloned()
            .collect();
        wanted[1].name = "  Next   up ".into();
        wanted.swap(0, 1);
        wanted.push(board::Column {
            name: "Waiting".into(),
            kind: "hold".into(),
            color: "amber".into(),
            ..Default::default()
        });
        let saved: board::ColumnsResponse = change(&mut changes, "POST", &path, board::columns_body(&wanted)).unwrap();
        let names: Vec<&str> = saved.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["Next up", "Ideas", "Building", "Shipped", "Waiting"]);
        assert_eq!(saved.columns[0].id, before.columns[1].id, "a known id is kept");
        let new = &saved.columns[4].id;
        assert!(new.len() == 16 && new.bytes().all(|b| b.is_ascii_hexdigit()), "{new}");
        // The board has them from then on, and the issue of the column that is gone stands in the
        // first column of its kind.
        let after: board::BoardResponse = get_with(&mut changes, &board::board_of_path(SHOP));
        assert_eq!(after.columns, saved.columns);
        let moved = after.issues.iter().find(|i| i.id == "iss06shop").unwrap();
        assert_eq!((moved.column.as_str(), moved.status.as_str()), ("", "in_progress"));
        assert_eq!(
            after.columns[crate::ui::board::data::shown_in(&after.columns, moved)].name,
            "Building"
        );
        // A column that changes its kind takes its issues with it.
        let mut held = saved.columns.clone();
        held[2].kind = "hold".into();
        let _: board::ColumnsResponse = change(&mut changes, "POST", &path, board::columns_body(&held)).unwrap();
        let after: board::BoardResponse = get_with(&mut changes, &board::board_of_path(SHOP));
        let working = after.issues.iter().find(|i| i.id == "iss07shop").unwrap();
        assert_eq!(
            (working.column.as_str(), working.status.as_str()),
            (held[2].id.as_str(), "hold")
        );
        // Other boards are as they were.
        let other: board::BoardResponse = get_with(&mut changes, &board::board_of_path("a1b2c3d4e5f60718"));
        assert_eq!(other.columns, board::default_columns());

        // What the engine refuses, in its words; nothing is stored then.
        let refused = |changes: &mut Changes, project: &str, columns: Value| {
            change::<board::ColumnsResponse>(
                changes,
                "POST",
                &board::columns_path(project),
                json!({ "columns": columns }),
            )
            .unwrap_err()
        };
        let one = |name: &str, kind: &str, color: &str, id: &str| json!({ "id": id, "name": name, "kind": kind, "color": color });
        assert_eq!(
            refused(&mut changes, SHOP, json!([])),
            "`columns` has 0 columns, a board has between 1 and 12"
        );
        let many: Vec<Value> = (0..13).map(|n| one(&format!("c{n}"), "todo", "grey", "")).collect();
        assert_eq!(
            refused(&mut changes, SHOP, json!(many)),
            "`columns` has 13 columns, a board has between 1 and 12"
        );
        assert_eq!(
            refused(&mut changes, SHOP, json!([one(" ", "todo", "grey", "")])),
            "column 1: `name` is empty, give the column a name"
        );
        assert_eq!(
            refused(
                &mut changes,
                SHOP,
                json!([one("Doing", "todo", "grey", ""), one("doing", "done", "grey", "")])
            ),
            "column 2: the name \"doing\" is taken by another column (capital letters make no difference)"
        );
        assert_eq!(
            refused(&mut changes, SHOP, json!([one("Doing", "later", "grey", "")])),
            "column 1: `kind` must be backlog, todo, in_progress, hold, done or canceled"
        );
        assert_eq!(
            refused(&mut changes, SHOP, json!([one("Doing", "todo", "pink", "")])),
            "column 1: `color` must be grey, navy, blue, teal, green, amber, red or violet"
        );
        assert_eq!(
            refused(
                &mut changes,
                SHOP,
                json!([one("Doing", "todo", "grey", "b7d2a4183f9a1c0e")])
            ),
            "column 1: `id` is not a column of this board, leave it empty for a new column",
            "the id of the column that was removed never comes back"
        );
        assert_eq!(
            refused(&mut changes, "nope", json!([one("Doing", "todo", "grey", "")])),
            "no such project: nope"
        );
        assert_eq!(
            refused(&mut changes, "", json!([one("Doing", "todo", "grey", "")])),
            "`project` is required: columns belong to the board of one project"
        );
        let after: board::BoardResponse = get_with(&mut changes, &board::board_of_path(SHOP));
        assert_eq!(after.columns, held);
    }

    #[test]
    fn an_issue_is_moved_set_and_made_as_the_engine_does_it() {
        let mut changes = Changes::default();
        let own: board::BoardResponse = get_with(&mut changes, &board::board_of_path(SHOP));
        let column = |name: &str| own.columns.iter().find(|c| c.name == name).unwrap().clone();
        let post = |changes: &mut Changes, path: &str, body: Value| change::<board::Issue>(changes, "POST", path, body);
        // Into a column: the kind comes with it, and the place is behind the others of the kind.
        let planned = board::issue_path("iss04shop");
        let moved = post(&mut changes, &planned, board::column_fields(&column("In review"))).unwrap();
        assert_eq!(
            (moved.column.as_str(), moved.status.as_str()),
            (column("In review").id.as_str(), "in_progress")
        );
        assert_eq!(moved.position, 4., "three are of that kind already");
        // With a place of its own.
        let placed = board::with(board::column_fields(&column("Building")), json!({ "position": 1.5 }));
        let moved = post(&mut changes, &planned, placed).unwrap();
        assert_eq!(
            (moved.column.as_str(), moved.position),
            (column("Building").id.as_str(), 1.5)
        );
        // A place alone keeps the column; a status alone takes the issue out of it.
        let moved = post(&mut changes, &planned, json!({ "position": 0.5 })).unwrap();
        assert_eq!(moved.column, column("Building").id);
        let moved = post(&mut changes, &planned, board::kind_fields("done")).unwrap();
        assert_eq!((moved.column.as_str(), moved.status.as_str()), ("", "done"));
        assert_eq!(
            post(&mut changes, &planned, json!({ "column": "nope" })).unwrap_err(),
            "no such column: nope"
        );
        // The service and the steps of the plan.
        let set = post(&mut changes, &planned, board::service_fields(Some("apps/web"))).unwrap();
        assert_eq!(set.service, "apps/web");
        assert_eq!(
            post(&mut changes, &planned, board::service_fields(None))
                .unwrap()
                .service,
            ""
        );
        let mut tasks = own.issues.iter().find(|i| i.id == "iss07shop").unwrap().tasks.clone();
        tasks[3].done = true;
        let ticked = post(
            &mut changes,
            &board::issue_path("iss07shop"),
            board::tasks_fields(&tasks),
        )
        .unwrap();
        assert_eq!((ticked.tasks_done(), &ticked.tasks), ((4, 7), &tasks));
        assert!(ticked.is_running(), "the rest of it is as it was");
        assert_eq!(
            post(&mut changes, &planned, json!({ "tasks": [{ "title": " " }] })).unwrap_err(),
            "task 1: `title` is empty, say what is to do"
        );
        // A new issue: in a column, for a service, with the next number.
        let body = json!({ "project_id": SHOP, "title": "Gift cards" });
        let body = board::with(
            board::with(body, board::column_fields(&column("Ready"))),
            board::service_fields(Some("apps/api")),
        );
        let new = post(&mut changes, board::issues_path(), body).unwrap();
        assert_eq!(
            (new.number, new.status.as_str(), new.service.as_str()),
            (10, "todo", "apps/api")
        );
        assert_eq!(new.column, column("Ready").id);
        assert!(new.id.len() == 16 && new.routes.work.pick.is_some() && new.tasks.is_empty());
        let plain = post(
            &mut changes,
            board::issues_path(),
            json!({ "project_id": MADE, "title": "First note" }),
        )
        .unwrap();
        assert_eq!(
            (plain.number, plain.status.as_str(), plain.column.as_str()),
            (1, "backlog", "")
        );
        assert_eq!(
            post(&mut changes, board::issues_path(), json!({ "project_id": SHOP })).unwrap_err(),
            "`title` is required, give it a name"
        );
        // The board and the page of the issue have all of it.
        let after: board::BoardResponse = get_with(&mut changes, &board::board_of_path(SHOP));
        assert_eq!(after.issues.len(), own.issues.len() + 1);
        assert!(after.issues.contains(&new) && after.issues.contains(&ticked));
        let detail: board::IssueDetail = get_with(&mut changes, &board::items_path("iss07shop", None));
        assert_eq!(detail.issue, ticked);
        assert!(!detail.items.is_empty());
        // What fixtures do not answer is refused as before.
        let refused = post(&mut changes, &board::run_path("iss04shop"), json!({ "mode": "plan" })).unwrap_err();
        assert_eq!(refused, read_only().to_string());
    }

    #[test]
    fn a_plan_of_the_samples_is_chosen_refined_and_approved_as_the_engine_does_it() {
        let mut changes = Changes::default();
        let own: board::BoardResponse = get_with(&mut changes, &board::board_of_path(SHOP));
        let issue = |id: &str| own.issues.iter().find(|i| i.id == id).unwrap().clone();
        let post = |changes: &mut Changes, path: &str, body: Value| change::<board::Issue>(changes, "POST", path, body);
        // Every task of the samples says what to do, within what the engine keeps.
        let planned: Vec<&board::Issue> = own.issues.iter().filter(|i| !i.tasks.is_empty()).collect();
        assert!(planned.len() >= 6);
        for task in planned.iter().flat_map(|i| &i.tasks) {
            assert!(!task.detail.is_empty() && task.detail.chars().count() <= DETAIL_MAX);
            assert!(task.detail.contains("Check: "), "a detail says how the task is checked");
        }
        // The plan that waits for approval: four of its five tasks are chosen.
        let waiting = issue("iss01shop");
        assert!(waiting.awaits_approval() && waiting.queue.is_none());
        assert_eq!((waiting.tasks_chosen(), waiting.next_task()), ((4, 5), Some(0)));
        assert!(waiting.tasks[4].skip && waiting.tasks.iter().filter(|t| t.skip).count() == 1);
        // A queue that is on at a middle task, which is the place of a task and no moment.
        let on = issue("iss07shop");
        assert!(on.is_running() && on.queue.as_ref().is_some_and(board::Queue::is_on));
        assert_eq!(on.task_at_work(), Some(3));
        assert!(on.tasks[2].done && !on.tasks[3].done);
        // One that failed says why, and can go on.
        let failed = issue("iss06shop");
        let queue = failed.queue.clone().unwrap();
        assert!(queue.is_failed() && queue.can_continue() && !queue.why.is_empty());
        assert_eq!(
            (queue.at, failed.task_at_work(), failed.next_task()),
            (Some(3), None, Some(3))
        );
        assert!(!failed.is_running() && !failed.awaits_approval());
        // A plan that is being written, and one that was not written.
        let written = issue("iss03shop");
        assert!(written.is_running() && written.run.mode.as_deref() == Some("plan") && written.awaits_approval());
        let not_written = issue("iss04shop");
        assert!(!not_written.is_running() && not_written.run.error.is_some() && not_written.awaits_approval());

        // The tasks keep what to do and whether they are left out; a detail is cut at its limit.
        let mut tasks = waiting.tasks.clone();
        (tasks[0].skip, tasks[4].skip) = (true, false);
        tasks[2].detail = "x".repeat(DETAIL_MAX + 10);
        let set = post(
            &mut changes,
            &board::issue_path("iss01shop"),
            board::tasks_fields(&tasks),
        )
        .unwrap();
        tasks[2].detail = "x".repeat(DETAIL_MAX);
        assert_eq!(set.tasks, tasks);
        assert_eq!((set.tasks_chosen(), set.next_task()), ((4, 5), Some(1)));

        // A refine: it runs, and the proposal comes with the conversation.
        let refine = board::refine_path("iss01shop");
        let ask = |changes: &mut Changes, path: &str, body: Value| change::<board::Refine>(changes, "POST", path, body);
        // Refused in the words of the engine: a place the plan does not have, and no place.
        assert_eq!(
            ask(&mut changes, &refine, board::refine_body(9, "Name a stand-in")).unwrap_err(),
            "the plan of this issue has no task 10, it has 5"
        );
        assert_eq!(
            ask(
                &mut changes,
                &refine,
                json!({ "task": "two", "note": "Name a stand-in" })
            )
            .unwrap_err(),
            "`task` must be the place of a task in the list, counted from 0"
        );
        let items =
            |changes: &mut Changes, id: &str| -> board::IssueDetail { get_with(changes, &board::items_path(id, None)) };
        assert_eq!(items(&mut changes, "iss01shop").refine, None, "nothing was asked for");
        let running = ask(&mut changes, &refine, board::refine_body(1, "Name a stand-in")).unwrap();
        assert!(running.is_running() && running.place() == Some(1) && running.by == "codex");
        // While it is written a second one is refused, for whichever task. Empty ideas are taken.
        assert_eq!(
            ask(&mut changes, &refine, board::refine_body(3, "")).unwrap_err(),
            "a model rewrites a task of this issue already, wait for it or drop that"
        );
        for _ in 0..REFINE_ANSWERS {
            assert_eq!(items(&mut changes, "iss01shop").refine.as_ref(), Some(&running));
        }
        let detail = items(&mut changes, "iss01shop");
        let proposal = detail.refine.clone().unwrap();
        assert!(proposal.is_done() && proposal.place() == Some(1) && proposal.error.is_none());
        let task = &set.tasks[1];
        assert!(proposal.title != task.title && proposal.files != task.files && proposal.detail != task.detail);
        assert!(!proposal.title.is_empty() && !proposal.files.is_empty() && !proposal.detail.is_empty());
        assert_eq!(
            detail.issue.tasks, set.tasks,
            "nothing of the issue changes before it is accepted"
        );
        assert_eq!(
            items(&mut changes, "iss01shop").refine,
            Some(proposal.clone()),
            "it waits"
        );
        // Accepted: the tasks with the proposal, then the proposal is dropped.
        let mut accepted = set.tasks.clone();
        accepted[1] = proposal.applied_to(&accepted[1]);
        let saved = post(
            &mut changes,
            &board::issue_path("iss01shop"),
            board::tasks_fields(&accepted),
        )
        .unwrap();
        assert_eq!(saved.tasks, accepted);
        let dropped: Value = change(&mut changes, "DELETE", &refine, Value::Null).unwrap();
        assert_eq!(dropped, json!({ "deleted": true }), "as the engine answers it");
        assert_eq!(items(&mut changes, "iss01shop").refine, None);
        // A task without a proposal of its own in the samples still gets one that differs.
        ask(&mut changes, &refine, board::refine_body(3, "")).unwrap();
        let proposal = (0..=REFINE_ANSWERS)
            .filter_map(|_| items(&mut changes, "iss01shop").refine)
            .last()
            .unwrap();
        let task = &saved.tasks[3];
        assert!(proposal.is_done() && proposal.place() == Some(3));
        assert!(proposal.title != task.title && proposal.files != task.files && proposal.detail != task.detail);
        // One that fails says why; dropping what is not there is no error.
        let refine = board::refine_path("iss08shop");
        ask(
            &mut changes,
            &refine,
            board::refine_body(0, "Per account, not per address"),
        )
        .unwrap();
        let failed = (0..=REFINE_ANSWERS)
            .filter_map(|_| items(&mut changes, "iss08shop").refine)
            .last()
            .unwrap();
        assert!(failed.is_failed() && failed.place() == Some(0) && failed.title.is_empty());
        assert_eq!(
            failed.error.as_deref(),
            Some("The model gave no answer in 120 seconds.")
        );
        let dropped: Value = change(&mut changes, "DELETE", &board::refine_path("iss02shop"), Value::Null).unwrap();
        assert_eq!(
            dropped,
            json!({ "deleted": true }),
            "the same answer when there was none"
        );
        assert!(change::<Value>(&mut changes, "DELETE", &board::refine_path("nosuch"), Value::Null).is_err());

        // The approval: a folder of its own, a queue that is on at the first chosen task, a run.
        let run = board::run_path("iss01shop");
        let approved = post(&mut changes, &run, board::run_body("work", true, "Mind the tone")).unwrap();
        assert!(approved.has_worktree() && approved.is_running() && !approved.awaits_approval());
        assert_eq!(
            approved.branch.as_deref(),
            Some("argus/1-write-down-how-a-release-is-cut")
        );
        assert_eq!(
            (approved.task_at_work(), approved.status.as_str()),
            (Some(1), "in_progress")
        );
        assert_eq!(approved.tasks, accepted, "the tasks are as they were approved");
        assert_eq!(
            post(&mut changes, &run, board::run_body("work", true, "")).unwrap_err(),
            "a model already works on this issue, stop that run or wait until it ends"
        );
        let after: board::BoardResponse = get_with(&mut changes, &board::board_of_path(SHOP));
        assert!(after.issues.contains(&approved));
        // Nothing is left to do: refused with a sentence. A run without the queue: as before.
        assert_eq!(
            post(
                &mut changes,
                &board::run_path("iss02shop"),
                board::run_body("work", true, "")
            )
            .unwrap_err(),
            "no chosen task is left to do: choose a task of the plan, or take the mark off one"
        );
        for body in [board::run_body("work", false, ""), board::run_body("plan", true, "")] {
            assert_eq!(
                post(&mut changes, &board::run_path("iss08shop"), body).unwrap_err(),
                read_only().to_string()
            );
        }

        // Stop: the run ends and the queue is stopped where it stands; the same request that
        // approved the plan goes on with it.
        let stop = |changes: &mut Changes, id: &str| -> board::Issue {
            change(changes, "POST", &board::stop_path(id), json!({})).unwrap()
        };
        let stopped = stop(&mut changes, "iss07shop");
        let queue = stopped.queue.clone().unwrap();
        assert!(!stopped.is_running() && !queue.is_on() && queue.can_continue() && !queue.is_failed());
        assert_eq!(
            (queue.at, stopped.next_task(), stopped.task_at_work()),
            (Some(3), Some(3), None)
        );
        assert_eq!(
            stop(&mut changes, "iss07shop"),
            stopped,
            "nothing runs: it is as it was"
        );
        let again = post(
            &mut changes,
            &board::run_path("iss07shop"),
            board::run_body("work", true, ""),
        )
        .unwrap();
        assert!(again.is_running() && again.task_at_work() == Some(3));
        // A queue that failed goes on the same way, at the task that is left.
        let failed = post(
            &mut changes,
            &board::run_path("iss06shop"),
            board::run_body("work", true, ""),
        )
        .unwrap();
        assert!(failed.is_running() && failed.task_at_work() == Some(3));
        // An issue without a queue: only its run ends.
        let plain = stop(&mut changes, "iss12a1b2");
        assert!(!plain.is_running() && plain.queue.is_none());

        // The conversation of a queue names each task it sent, in their order, and the one that
        // runs is the task the queue is at.
        for (id, sent) in [("iss07shop", 4), ("iss06shop", 4)] {
            let mut fresh = Changes::default();
            let detail: board::IssueDetail = get_with(&mut fresh, &board::items_path(id, None));
            let said = detail.items.iter().filter(|item| item.kind == "user");
            let tasks: Vec<&str> = said.filter_map(|item| item.text.strip_prefix("Task ")).collect();
            let titles = detail.issue.tasks.iter().take(sent).enumerate();
            let wanted: Vec<String> = titles.map(|(at, task)| format!("{}: {}", at + 1, task.title)).collect();
            assert_eq!(tasks, wanted, "{id}");
            assert_eq!(
                detail.issue.queue.as_ref().and_then(|queue| queue.at),
                Some(sent as i64 - 1)
            );
        }
    }

    #[test]
    fn a_project_is_made_named_and_removed_as_the_engine_does_it() {
        use crate::api::projects::{
            ProjectAnswer, ProjectRemoved, Service, make_project_body, project_change_path, projects_path, rename_body,
            services_body,
        };
        let mut changes = Changes::default();
        let listed = |changes: &mut Changes| get_with::<ProjectsResponse>(changes, &projects_path()).projects;
        let before = listed(&mut changes).len();
        let post = |changes: &mut Changes, path: &str, body: Value| {
            change::<ProjectAnswer>(changes, "POST", path, body).map(|answer| answer.project)
        };
        let remove = |changes: &mut Changes, id: &str| {
            change::<ProjectRemoved>(changes, "DELETE", &project_change_path(id), Value::Null)
        };
        // A plain folder becomes a project of the user's.
        let garden = post(
            &mut changes,
            &projects_path(),
            make_project_body("/Users/dev/notes/garden/", Some("Garden")),
        )
        .unwrap();
        assert!(garden.made && garden.key_kind == "folder" && !garden.has_services());
        assert_eq!(
            (garden.name.as_str(), garden.root.as_str()),
            ("Garden", "/Users/dev/notes/garden")
        );
        assert_eq!(garden.id.len(), 16);
        assert_eq!(listed(&mut changes).len(), before + 1);
        let detail: ProjectDetail = get_with(&mut changes, &project_path(&garden.id, false));
        assert_eq!(detail.project, garden);
        let _: SessionsResponse = get_with(&mut changes, sessions_path());
        // The same folder again is the same project; a name that is left out keeps the one it has.
        let again = post(
            &mut changes,
            &projects_path(),
            make_project_body("/Users/dev/notes/garden", None),
        )
        .unwrap();
        assert_eq!(again, garden);
        // A name, the found one again, and services.
        let path = project_change_path(&garden.id);
        assert_eq!(post(&mut changes, &path, rename_body("Beds")).unwrap().name, "Beds");
        assert_eq!(post(&mut changes, &path, rename_body("")).unwrap().name, "garden");
        let services = [
            Service {
                name: "North".into(),
                path: "./beds/north/".into(),
            },
            Service {
                name: String::new(),
                path: "beds/south".into(),
            },
        ];
        let set = post(&mut changes, &path, services_body(Some(&services))).unwrap();
        let named: Vec<(&str, &str)> = set
            .services
            .iter()
            .map(|s| (s.name.as_str(), s.path.as_str()))
            .collect();
        assert_eq!(named, [("North", "beds/north"), ("south", "beds/south")]);
        assert!(
            post(&mut changes, &path, services_body(None))
                .unwrap()
                .services
                .is_empty(),
            "found again: none"
        );
        let found = post(
            &mut changes,
            &project_change_path(SHOP),
            services_body(Some(&services[..1])),
        )
        .unwrap();
        assert_eq!(found.services.len(), 1);
        assert_eq!(
            post(&mut changes, &project_change_path(SHOP), services_body(None))
                .unwrap()
                .services
                .len(),
            4
        );
        // Removed: nobody works with it any more. Its folder is nobody's business, and its issues
        // leave those of all projects.
        let gone = || {
            Ok(ProjectRemoved {
                removed: true,
                listed: false,
            })
        };
        let open = |changes: &mut Changes, id: &str| {
            let listed = listed(changes);
            listed.iter().any(|project| project.id == id && project.is_open())
        };
        assert!(open(&mut changes, &garden.id));
        assert_eq!(remove(&mut changes, &garden.id), gone());
        assert!(!open(&mut changes, &garden.id));
        let issues = |changes: &mut Changes| {
            let board: board::BoardResponse = get_with(changes, board::board_path());
            board.issues.iter().filter(|issue| issue.project_id == SHOP).count()
        };
        let noted = issues(&mut changes);
        assert!(noted > 0 && open(&mut changes, SHOP));
        assert_eq!(remove(&mut changes, SHOP), gone());
        assert!(!open(&mut changes, SHOP) && issues(&mut changes) == 0);
        // Opened again, it is the same one with all it had.
        let back = post(
            &mut changes,
            &projects_path(),
            make_project_body("/Users/dev/src/shop-mono", None),
        )
        .unwrap();
        assert_eq!((back.id.as_str(), back.name.as_str()), (SHOP, "shop-mono"));
        assert!(open(&mut changes, SHOP) && issues(&mut changes) == noted);

        // Another folder for a project that is there.
        let demo = "a1b2c3d4e5f60718";
        let moved = post(
            &mut changes,
            &project_change_path(demo),
            json!({ "root": "/Users/dev/work/demo/" }),
        )
        .unwrap();
        assert_eq!(
            (moved.id.as_str(), moved.name.as_str(), moved.root.as_str()),
            (demo, "argus-demo", "/Users/dev/work/demo")
        );

        // What the engine refuses, in its words.
        let words = |changes: &mut Changes, path: &str, body: Value| post(changes, path, body).unwrap_err();
        assert_eq!(
            words(&mut changes, &projects_path(), json!({})),
            "`root` is required: the folder of the project, as an absolute path"
        );
        assert_eq!(
            words(&mut changes, &projects_path(), json!({ "root": "notes" })),
            "`root` must be an absolute path, got notes"
        );
        assert_eq!(
            words(
                &mut changes,
                &projects_path(),
                json!({ "root": "/n", "name": "n".repeat(81) })
            ),
            "`name` has 81 characters, at most 80 are allowed"
        );
        assert_eq!(
            words(
                &mut changes,
                &project_change_path(demo),
                json!({ "root": "/Users/dev/src/shop-mono" })
            ),
            "the project shop-mono has this folder already"
        );
        assert_eq!(
            words(&mut changes, &project_change_path(demo), json!({ "color": "blue" })),
            "give `name`, `services` or `root`: nothing else of a project can be set"
        );
        assert_eq!(
            words(
                &mut changes,
                &project_change_path(demo),
                json!({ "services": [{ "path": "a" }, { "path": "./a/" }] })
            ),
            "service 2: the folder a is listed twice"
        );
        assert_eq!(
            words(
                &mut changes,
                &project_change_path(demo),
                json!({ "services": [{ "path": "../up" }] })
            ),
            "service 1: `path` must be a folder inside the project, relative to its root"
        );
        assert_eq!(
            words(&mut changes, &project_change_path("nope"), rename_body("x")),
            "no such project: nope"
        );
    }

    #[test]
    fn decoding_and_slugs() {
        assert_eq!(percent_decode("%2Fx%20y%2Fwt"), "/x y/wt");
        assert_eq!(percent_decode("a%2"), "a%2");
        assert_eq!(percent_decode("%zz"), "%zz");
        assert_eq!(slug("src/ui/a.rs"), "src_ui_a_rs");
        assert_eq!(query_param("a=1&worktree=%2Fw", "worktree").as_deref(), Some("/w"));
    }

    #[test]
    fn every_fixture_follows_the_contract() {
        let projects: ProjectsResponse = get("projects");
        assert!(projects.projects.len() >= 5);
        assert!(projects.projects.iter().any(|p| p.missing));
        for project in &projects.projects {
            let detail: ProjectDetail = get(&project_path(&project.id, false));
            assert_eq!(detail.project.id, project.id);
            assert!(detail.sessions.iter().all(|s| !s.background), "{}", project.name);
            let with_background: ProjectDetail = get(&project_path(&project.id, true));
            assert!(with_background.sessions.len() >= detail.sessions.len());
        }

        let main = &projects.projects[0];
        let detail: ProjectDetail = get(&project_path(&main.id, true));
        assert!(detail.sessions.iter().any(|s| s.background));
        assert!(detail.worktrees.iter().any(|w| w.missing));
        assert!(detail.worktrees.iter().any(|w| w.locked));

        let commits: CommitsResponse = get(&commits_path(&main.id, 300));
        assert!(commits.commits.len() > 40);
        assert!(commits.commits.iter().any(|c| c.parents.len() > 1));
        assert!(commits.commits.iter().any(|c| c.agent.as_deref() == Some("codex")));
        assert!(!commits.wip.is_empty());
        let limited: CommitsResponse = get(&commits_path(&main.id, 10));
        assert_eq!(limited.commits.len(), 10);
        let rows = lanes::compute_graph_with_wip(&commits.commits, &commits.wip);
        assert_eq!(rows.len(), commits.commits.len() + commits.wip.len());
        assert!(lanes::max_width(&rows) >= 2);

        for session in &detail.sessions {
            let trace: SessionTrace = get(&trace_path(&session.id));
            assert_eq!(trace.id, session.id);
            assert!(!trace.events.is_empty());
        }
        let tail: SessionTrace = get(&format!("{}?after=5", trace_path(&detail.sessions[0].id)));
        assert!(tail.events.iter().all(|e| e.seq > 5));

        let mut reviewed = 0;
        for worktree in detail.worktrees.iter().filter(|w| !w.missing) {
            let review: Review = get(&review_path(&main.id, &worktree.path));
            assert_eq!(review.worktree, worktree.path);
            for file in &review.files {
                let diff: FileDiff = get(&diff_path(&main.id, &worktree.path, &file.path));
                assert_eq!(diff.path, file.path);
                assert!(!diff.hunks.is_empty());
                reviewed += 1;
            }
        }
        assert!(reviewed > 5);
        let gone = detail.worktrees.iter().find(|w| w.missing).unwrap();
        let error = get_bytes_in(&fixture_dir(), &review_path(&main.id, &gone.path)).unwrap_err();
        assert!(matches!(error, ApiError::Status { status: 400, .. }));
        assert!(get_bytes_in(&fixture_dir(), "nope").unwrap_err().is_missing_endpoint());
    }

    #[test]
    fn the_samples_of_git_fit_their_worktrees() {
        use crate::api::projects::{GitState, git_path};
        let projects: ProjectsResponse = get("projects");
        let mut pull_requests = Vec::new();
        for project in &projects.projects[..2] {
            let detail: ProjectDetail = get(&project_path(&project.id, false));
            for worktree in detail.worktrees.iter().filter(|w| !w.missing) {
                let review: Review = get(&review_path(&project.id, &worktree.path));
                let state: GitState = get(&git_path(&project.id, &worktree.path, false));
                assert_eq!(state.branch, worktree.branch.clone().unwrap_or_default());
                assert_eq!((state.changed, state.ahead), (worktree.dirty, worktree.ahead_default));
                assert_eq!(
                    (state.changed, state.ahead),
                    (review.dirty, review.commits.len() as i64)
                );
                assert_eq!(state.upstream, worktree.upstream.clone().unwrap_or_default());
                assert_eq!(state.pr, None, "it was not asked for");
                let asked: GitState = get(&git_path(&project.id, &worktree.path, true));
                pull_requests.extend(asked.pr.map(|pr| pr.number));
            }
        }
        assert_eq!(pull_requests, [41], "as in `reviewer-targets.json`");
    }

    #[test]
    fn the_samples_of_the_newer_pages_fit_together() {
        let projects: ProjectsResponse = get("projects");
        let known = |id: &str| projects.projects.iter().any(|p| p.id == id);

        let all: SessionsResponse = get(sessions_path());
        assert_eq!(all.total as usize, all.sessions.len());
        assert!(all.sessions.iter().all(|s| known(&s.project_id) && !s.background));
        let live: LiveResponse = get(live_path());
        assert!(live.sessions.iter().any(|s| s.status == "running"));
        for (range, count) in [("24h", 24), ("7d", 7), ("30d", 30), ("1y", 371)] {
            let series: UsageSeries = get(&usage_series_path(range));
            assert_eq!((series.range.as_str(), series.buckets.len()), (range, count));
            assert_eq!(series.totals.input, series.buckets.iter().map(|b| b.input).sum::<i64>());
        }

        let board: board::BoardResponse = get(board::board_path());
        for issue in &board.issues {
            assert!(known(&issue.project_id));
            assert!(board::COLUMNS.iter().any(|(status, _)| *status == issue.status));
            assert!(
                issue
                    .contexts
                    .iter()
                    .all(|id| board.contexts.iter().any(|c| c.id == *id))
            );
        }

        let reviews: reviewer::ReviewsResponse = get(reviewer::reviews_path());
        for review in &reviews.reviews {
            let detail: reviewer::ReviewDetail = get(&reviewer::review_path(&review.id));
            assert_eq!(&detail.review, review);
            for item in detail.items.iter().filter(|i| i.kind == "finding") {
                assert!(review.findings.iter().any(|f| f.id == item.text));
            }
            let tail: reviewer::ReviewDetail = get(&reviewer::review_after_path(&review.id, 1));
            assert_eq!(tail.items.len() + 1, detail.items.len());
        }
        let status: reviewer::ReviewerStatus = get(reviewer::reviewer_path());
        assert!(status.route.pick.is_some() && status.gh.login.is_some());
        let targets: reviewer::Targets = get(&reviewer::targets_path("a1b2c3d4e5f60718"));
        assert!(!targets.prs.is_empty() && targets.error.is_none());
        let draft: reviewer::GithubDraft = get(&reviewer::review_action_path("rev1", "github"));
        assert_eq!(draft.comments.len(), 2);
    }

    #[test]
    fn the_samples_of_the_chats_fit_together() {
        let status: chat::ChatStatus = get(chat::chat_path());
        assert!(status.codex.ready && status.is_through() && status.models.iter().any(|m| m.is_default));
        let states: Vec<&str> = status.threads.iter().map(|t| t.state.as_str()).collect();
        for state in ["idle", "running", "waiting", "failed", "elsewhere"] {
            assert!(states.contains(&state), "{state}");
        }
        let now = crate::ui::widgets::unix_now();
        assert!(
            status
                .threads
                .iter()
                .all(|t| t.updated_at <= now && t.updated_at > now - 200_000)
        );
        let mut asked: Vec<String> = Vec::new();
        for thread in &status.threads {
            let path = chat::thread_path(&thread.id);
            let detail: chat::ChatDetail = get(&path);
            assert_eq!(&detail.thread, thread);
            assert_eq!(detail.questions.is_empty(), !thread.is_waiting(), "{}", thread.id);
            asked.extend(detail.questions.iter().map(|q| q.kind.clone()));
            let half = detail.items.len() as i64 / 2;
            let rest = |epoch: &str| get::<chat::ChatDetail>(&chat::thread_after_path(&thread.id, half, epoch)).items;
            assert_eq!(rest(&detail.epoch).len() as i64, detail.items.len() as i64 - half);
            assert_eq!(rest("before the restart"), detail.items);
        }
        for kind in ["command", "edit", "permissions", "choice", "mcp"] {
            assert!(asked.iter().any(|k| k == kind), "{kind}");
        }

        let list = |query: chat::ThreadsQuery| get::<chat::ThreadsResponse>(&chat::threads_path(&query));
        let first = list(chat::ThreadsQuery::default());
        let more = list(chat::ThreadsQuery {
            cursor: first.next.clone(),
            ..Default::default()
        });
        assert!(first.threads.len() == CHATS && !more.threads.is_empty() && more.next.is_none());
        assert!(first.threads.last().unwrap().updated_at >= more.threads[0].updated_at);
        let found = list(chat::ThreadsQuery {
            project: Some("b2c3d4e5f6071829".into()),
            search: "Retry".into(),
            ..Default::default()
        });
        assert_eq!(
            found.threads.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["command"]
        );
        let archived = list(chat::ThreadsQuery {
            archived: true,
            ..Default::default()
        });
        assert!(archived.threads.len() == 2 && archived.threads.iter().all(|t| t.archived));
    }

    #[test]
    fn a_state_of_the_chats_is_a_folder_with_what_is_different() {
        let folder = |name: &str| fixture_dir().with_file_name(name);
        let status = |name: &str| {
            let bytes = get_bytes_in(&folder(name), chat::chat_path()).unwrap_or_else(|e| panic!("{name}: {e}"));
            from_value::<chat::ChatStatus>(&serde_json::from_slice(&bytes).unwrap())
        };
        for name in ["chat-missing", "chat-too-old", "chat-signed-out"] {
            assert!(
                !status(name).codex.ready && !status(name).codex.error.is_empty(),
                "{name}"
            );
        }
        assert!(status("chat-starting").codex.is_starting());
        // Without Codex there are the chats with a model of this computer.
        let own = status("chat-own");
        assert!(!own.codex.ready && own.has_chats() && own.threads.iter().all(chat::Thread::is_own));
        assert!(!status("chat-around").is_through() && status("chat-around").wrap.state == "untrusted");
        assert!(status("chat-none").codex.ready && status("chat-none").threads.is_empty());
        let threads = chat::threads_path(&chat::ThreadsQuery::default());
        let refused = |name: &str, path: &str| get_bytes_in(&folder(name), path).unwrap_err();
        assert!(refused("chat-older-engine", chat::chat_path()).is_missing_endpoint());
        assert!(refused("chat-older-engine", &threads).is_missing_endpoint());
        assert!(!refused("chat-broken", &threads).is_missing_endpoint());
        assert!(
            get_bytes_in(&folder("chat-around"), "projects").is_ok(),
            "the rest is as always"
        );
    }

    /// The answers of a daemon that read an invented project, with one guessed key added by hand.
    #[test]
    fn the_samples_of_the_tables_and_of_a_profile_fit_together() {
        let root = "/Users/dev/src/payments/payments-api";
        let schema_of = |root: &str| format!("schema?repo={}", encode_component(root));
        let known: schema::Known = get(&schema_of(root));
        let ids: Vec<String> = known.databases.iter().map(schema::Database::id).collect();
        assert_eq!(ids, ["migrations:db/migrations", "snapshot:reporting", "models:risk"]);
        let uncertain: Vec<&str> = known.databases[0]
            .tables
            .iter()
            .filter(|t| !t.certain)
            .map(|t| t.name.as_str())
            .collect();
        assert_eq!(uncertain, ["disputes"]);
        for database in &known.databases {
            let lines = tables_text::lines(database);
            assert!(lines.iter().all(|l| l.to.is_some()), "{}", database.name);
            assert_eq!(lines.iter().any(|l| l.guessed), database.name == "reporting");
        }
        assert!(get::<schema::Known>(&schema_of("/elsewhere")).databases.is_empty());

        let list: profiles::ProfilesResponse = get(&profiles::profiles_path(root));
        let id = &list.profiles[0].id;
        let calls: profiles::Calls = get(&profiles::calls_path(id, root));
        let tree = flame::Tree::new(&calls).expect("calls that fit together");
        assert_eq!(
            (tree.total(), &calls.profile.title),
            (list.profiles[0].total, &list.profiles[0].title)
        );
        let hot: profiles::Hot = get(&profiles::hot_path(id, root));
        // The list beside the graph starts with the function Codex reads first.
        let first = &calls.symbols[0];
        let line = format!(
            "1. {}:{}-{} {}",
            first.path, first.start_line, first.end_line, first.name
        );
        assert!(hot.text.unwrap().contains(&line), "{line}");
        assert!(
            get::<profiles::ProfilesResponse>(&profiles::profiles_path("/elsewhere"))
                .profiles
                .is_empty()
        );
    }

    #[test]
    fn the_samples_of_the_providers_fit_together() {
        let answer: providers::ProvidersResponse = get(providers::providers_path());
        let provider = |id: &str| answer.providers.iter().find(|p| p.id == id);
        assert_eq!(answer.providers.len(), 4);
        for known in &answer.providers {
            assert_eq!(known.name, providers::provider_name(&known.id));
            let _: providers::ModelsResponse = get(&providers::models_path(&known.id));
        }
        let of_a_provider = |pick: &providers::Use| provider(&pick.provider).is_some();
        assert!(answer.default.as_ref().is_some_and(of_a_provider));
        assert!(answer.rules.iter().all(|rule| of_a_provider(&rule.pick)));
        let reviews_in = |project: &str| {
            let status: reviewer::ReviewerStatus = get(&reviewer::reviewer_in_path(project));
            status.route.pick.expect("a model")
        };
        let rule_of = |project: Option<&str>| {
            let about = |r: &&providers::Rule| r.work.as_deref() == Some("review") && r.project.as_deref() == project;
            answer.rules.iter().find(about).map(|r| r.pick.clone())
        };
        assert_eq!(Some(reviews_in("a1b2c3d4e5f60718")), rule_of(None));
        assert_eq!(Some(reviews_in("d4e5f60718293a4b")), rule_of(Some("d4e5f60718293a4b")));

        let board: board::BoardResponse = get(board::board_path());
        for issue in &board.issues {
            let detail: board::IssueDetail = get(&board::items_path(&issue.id, None));
            assert_eq!(&detail.issue, issue);
            for run in detail.items.iter().filter(|i| i.kind == "run") {
                assert!(run.pick.as_ref().is_some_and(of_a_provider) && !run.label.is_empty());
            }
            let tail: board::IssueDetail = get(&board::items_path(&issue.id, Some(1)));
            assert_eq!(tail.items.len(), detail.items.len().saturating_sub(1));
        }
    }
}
