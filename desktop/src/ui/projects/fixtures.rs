//! Sample answers for the pages that show sessions, projects, the board and code reviews, to work
//! on the app without a daemon that has any.
//!
//! **Debug builds only:** `ARGUS_DESKTOP_FIXTURES=1` makes every project API call of these
//! views read `desktop/fixtures/projects/*.json` instead of the daemon (another folder with
//! `ARGUS_DESKTOP_FIXTURES_DIR`). The files follow DESIGN.md section 4 exactly; the router
//! below adds only what the daemon does with query parameters (`background`, `limit`,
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
//! | `sessions` | the sessions of every `project-<id>.json` |
//! | `live`, `board`, `reviews`, `providers` | `<path>.json` |
//! | `schema?repo=R` (a POST with the folder in its body) | `schema-<name of R>.json` (none: no database) |
//! | `profiles?repo=R` | `profiles-<name of R>.json` (none: no profile) |
//! | `profiles/<id>/calls`, `profiles/<id>/hot` | `profile-calls-<id>.json`, `profile-hot-<id>.json` |
//! | `reviewer[?project=<id>]` | `reviewer-<id>.json` (a project with a rule of its own), else `reviewer.json` |
//! | `board/issues/<id>/items[?after=S]` | `issue-items-<id>.json` (none: no conversation yet) with the issue of `board.json` |
//! | `providers/<id>/models` | `provider-models-<id>.json` |
//! | `usage/series?range=R` | `usage-R.json` |
//! | `reviewer/targets` | `reviewer-targets.json` |
//! | `reviews/<id>[?after=S]`, `reviews/<id>/github` | `agent-review-<id>.json`, `agent-review-github.json` |
//!
//! Changes are refused ([`read_only`]).

use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::api::ApiError;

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

fn read(dir: &Path, name: &str) -> Result<Value, ApiError> {
    let bytes = std::fs::read(dir.join(name)).map_err(|_| not_found(name))?;
    serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(format!("{name}: {e}")))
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

/// [`get_bytes`] against an explicit folder (tests).
pub fn get_bytes_in(dir: &Path, path: &str) -> Result<Vec<u8>, ApiError> {
    let (route, query) = path.split_once('?').unwrap_or((path, ""));
    let segments: Vec<String> = route.split('/').map(percent_decode).collect();
    let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
    match segments.as_slice() {
        ["projects"] => encode(&read(dir, "projects.json")?),
        ["projects", id] => {
            let mut detail = read(dir, &format!("project-{id}.json"))?;
            if query_param(query, "background").as_deref() != Some("1")
                && let Some(sessions) = detail.get_mut("sessions").and_then(Value::as_array_mut)
            {
                sessions.retain(|s| !s.get("background").and_then(Value::as_bool).unwrap_or(false));
            }
            encode(&detail)
        }
        ["sessions"] => {
            let projects = read(dir, "projects.json")?;
            let mut all: Vec<Value> = Vec::new();
            for project in projects["projects"].as_array().into_iter().flatten() {
                let detail = read(
                    dir,
                    &format!("project-{}.json", project["id"].as_str().unwrap_or_default()),
                )?;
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
        [name @ ("live" | "board" | "reviews" | "providers")] => encode(&read(dir, &format!("{name}.json"))?),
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
            let board = read(dir, "board.json")?;
            let issue = board["issues"]
                .as_array()
                .into_iter()
                .flatten()
                .find(|i| i["id"] == *id);
            let issue = issue.ok_or_else(|| bad_request("no such issue"))?;
            let mut detail = read(dir, &format!("issue-items-{}.json", slug(id)))
                .unwrap_or_else(|_| serde_json::json!({ "items": [] }));
            detail["issue"] = issue.clone();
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
        CommitsResponse, FileDiff, LiveResponse, ProjectDetail, ProjectsResponse, Review, SessionTrace,
        SessionsResponse, UsageSeries, commits_path, diff_path, live_path, project_path, review_path, sessions_path,
        trace_path, usage_series_path,
    };
    use crate::api::{board, encode_component, profiles, providers, reviewer, schema};
    use crate::ui::projects::{flame, lanes, tables_text};

    fn fixture_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/projects")
    }

    fn get<T: serde::de::DeserializeOwned + Default>(path: &str) -> T {
        let bytes = get_bytes_in(&fixture_dir(), path).unwrap_or_else(|e| panic!("{path}: {e}"));
        from_value(&serde_json::from_slice::<Value>(&bytes).unwrap())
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

    /// The answers of a daemon that read an invented project, with one guessed key added by hand.
    #[test]
    fn the_samples_of_the_tables_and_of_a_profile_fit_together() {
        let root = "/Users/dev/src/payments-api";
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
