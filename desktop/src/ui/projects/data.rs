//! Data of the selected project, shared by its views and the list column: `GET projects/<id>` (sessions,
//! worktrees, branches) and, once the Branches view asked for it, `GET projects/<id>/commits`.
//!
//! - **Off the main thread.** HTTP and JSON parsing run on the background executor.
//! - **Notify only on change.** An answer whose bytes hash like the last one is not parsed and
//!   does not notify; a refetch that fails keeps the last good value (shown dimmed by the views).
//! - **When it refetches.** On a project switch, when the project's row in the 5 s `GET projects`
//!   poll changed (new activity, new counts), on the "show background" toggle and on demand.
//! - **Every project's sessions** (`GET sessions`) are kept too, for "All sessions" and the
//!   search: asked for again whenever the project list changed while one of them is shown.
//! - **Fixtures.** With `ARGUS_DESKTOP_FIXTURES=1` (debug builds) every call goes to
//!   [`super::fixtures`] instead of the daemon, and the fixture project list is put into
//!   `AppState`, since the shared projects poll talks to the daemon.

use std::sync::Arc;

use gpui::{AppContext as _, Context, Entity, SharedString, Subscription, Task};
use serde::de::DeserializeOwned;
use serde_json::Value;

use super::{fixtures, selftest};
use crate::api::models::from_value;
use crate::api::projects::{
    CodexSession, CommitsResponse, FolderLook, Project, ProjectAnswer, ProjectDetail, ProjectRemoved, ProjectsResponse,
    Service, SessionsResponse, Worktree, commits_path, folder_body, look_path, make_project_body, project_change_path,
    project_path, projects_path, rename_body, services_body, sessions_path,
};
use crate::api::{ApiError, Client, encode_component, schema};
use crate::log::{debug, info};
use crate::state::{AppState, RepoTab, content_hash};

/// Commits asked for by the Branches view.
pub const COMMITS_LIMIT: usize = 300;

/// Raw answer of an API path: the daemon, or a fixture when the fixture switch is on.
pub fn fetch_bytes(client: &Client, path: &str) -> Result<Vec<u8>, ApiError> {
    if fixtures::enabled() {
        fixtures::get_bytes(path)
    } else {
        client.get_bytes(path)
    }
}

/// `GET path`, parsed leniently into `T`. Blocking: call it on the background executor.
pub fn get<T: DeserializeOwned + Default>(client: &Client, path: &str) -> Result<T, ApiError> {
    let value: Value =
        serde_json::from_slice(&fetch_bytes(client, path)?).map_err(|e| ApiError::Decode(e.to_string()))?;
    Ok(from_value(&value))
}

/// `POST schema` for a folder, as bytes: a question that changes nothing, so fixtures answer it too.
pub fn ask_schema(client: &Client, folder: &str) -> Result<Vec<u8>, ApiError> {
    if fixtures::enabled() {
        fixtures::get_bytes(&format!("{}?repo={}", schema::SCHEMA, encode_component(folder)))
    } else {
        client.post_bytes(schema::SCHEMA, &schema::body(folder))
    }
}

/// Like [`get`] for answers that wait for a program or a provider.
pub fn get_slow<T: DeserializeOwned + Default>(client: &Client, path: &str) -> Result<T, ApiError> {
    if fixtures::enabled() {
        return get(client, path);
    }
    client.get_slow(path)
}

/// `POST path` with a JSON body. Fixtures answer the changes of the board's columns, of an
/// issue and of the projects, and refuse the others ([`fixtures::change_in`]).
pub fn post<T: DeserializeOwned + Default>(client: &Client, path: &str, body: &Value) -> Result<T, ApiError> {
    if fixtures::enabled() {
        return fixtures::post(path, body).map(|answer| from_value(&answer));
    }
    client.post(path, body)
}

/// Like [`post`] for calls that can take minutes (a worktree of a large repository).
pub fn post_slow<T: DeserializeOwned + Default>(client: &Client, path: &str, body: &Value) -> Result<T, ApiError> {
    if fixtures::enabled() {
        return Err(fixtures::read_only());
    }
    client.post_slow(path, body)
}

/// Like [`post_slow`] for the changes the samples can show the end of.
pub fn post_long<T: DeserializeOwned + Default>(client: &Client, path: &str, body: &Value) -> Result<T, ApiError> {
    match fixtures::enabled() {
        true => post(client, path, body),
        false => post_slow(client, path, body),
    }
}

/// `DELETE path`; fixtures only remove a project.
pub fn delete(client: &Client, path: &str) -> Result<Value, ApiError> {
    if fixtures::enabled() {
        return fixtures::delete(path);
    }
    client.delete(path)
}

/// Makes a project of a folder (an absolute path), with the name the user gave it, and answers
/// it: the project of the repository the folder lies in, else one of the folder itself.
/// Blocking, as the three below; an error has the engine's words. Afterwards
/// [`AppState::refresh`] asks for the list again.
pub fn make_project(client: &Client, root: &str, name: Option<&str>) -> Result<Project, ApiError> {
    let answer: ProjectAnswer = post(client, &projects_path(), &make_project_body(root, name))?;
    Ok(answer.project)
}

/// What the folder `root` would be as a project.
pub fn look_at(client: &Client, root: &str) -> Result<FolderLook, ApiError> {
    let path = look_path(root);
    let bytes = match fixtures::enabled() {
        true => fixtures::get_bytes(&path),
        false => client.get_bytes(&path),
    };
    let value: Value = serde_json::from_slice(&bytes?).unwrap_or_default();
    Ok(from_value(&value))
}

/// Gives a project another folder; its name, its issues and its chats stay with it.
pub fn move_project(client: &Client, id: &str, root: &str) -> Result<Project, ApiError> {
    let answer: ProjectAnswer = post(client, &project_change_path(id), &folder_body(root))?;
    Ok(answer.project)
}

/// Gives a project a name of the user's own; an empty one brings the found name back.
pub fn rename_project(client: &Client, id: &str, name: &str) -> Result<Project, ApiError> {
    let answer: ProjectAnswer = post(client, &project_change_path(id), &rename_body(name))?;
    Ok(answer.project)
}

/// Sets the services of a project; `None`: the engine finds them again.
pub fn set_services(client: &Client, id: &str, services: Option<&[Service]>) -> Result<Project, ApiError> {
    let answer: ProjectAnswer = post(client, &project_change_path(id), &services_body(services))?;
    Ok(answer.project)
}

/// Removes a project the user made from Argus (never its folder), or forgets the name and the
/// services the user gave another one. [`ProjectRemoved::listed`]: it is still in the list.
pub fn remove_project(client: &Client, id: &str) -> Result<ProjectRemoved, ApiError> {
    Ok(from_value(&delete(client, &project_change_path(id))?))
}

/// Result of one fetch.
pub enum Fetch<T> {
    /// Same bytes as the previous answer.
    Unchanged,
    /// New value and the hash of its bytes.
    Changed(Arc<T>, u64),
}

/// `GET path`, parsed leniently into `T` unless the bytes hash to `previous`. Blocking: call it
/// on the background executor.
pub fn fetch<T: DeserializeOwned + Default>(client: &Client, path: &str, previous: u64) -> Result<Fetch<T>, ApiError> {
    parse(fetch_bytes(client, path)?, previous)
}

/// Like [`fetch`] for an answer that waits for a program: the engine gives the user's `gh` 20
/// seconds, which is more than an ordinary call waits.
pub fn fetch_slow<T: DeserializeOwned + Default>(
    client: &Client,
    path: &str,
    previous: u64,
) -> Result<Fetch<T>, ApiError> {
    let bytes = match fixtures::enabled() {
        true => fixtures::get_bytes(path),
        false => client.get_bytes_slow(path),
    };
    parse(bytes?, previous)
}

fn parse<T: DeserializeOwned + Default>(bytes: Vec<u8>, previous: u64) -> Result<Fetch<T>, ApiError> {
    let hash = content_hash(&bytes);
    if hash == previous {
        return Ok(Fetch::Unchanged);
    }
    let value: Value = serde_json::from_slice(&bytes).map_err(|e| ApiError::Decode(e.to_string()))?;
    Ok(Fetch::Changed(Arc::new(from_value(&value)), hash))
}

/// A value fetched from the daemon: the last good value, the last error, a loading flag.
pub struct Remote<T> {
    pub value: Option<Arc<T>>,
    pub error: Option<SharedString>,
    /// A fetch is in flight.
    pub loading: bool,
    /// The API path the value belongs to.
    pub key: String,
    hash: u64,
    task: Option<Task<()>>,
}

impl<T> Default for Remote<T> {
    fn default() -> Self {
        Self {
            value: None,
            error: None,
            loading: false,
            key: String::new(),
            hash: 0,
            task: None,
        }
    }
}

impl<T> Remote<T> {
    /// Forgets everything and cancels the fetch in flight.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// True while nothing has arrived for the current key and a fetch is running.
    pub fn is_first_load(&self) -> bool {
        self.loading && self.value.is_none() && self.error.is_none()
    }

    /// Starts a fetch of `key`: a new key drops the old value. Returns the hash to compare with.
    fn begin(&mut self, key: &str) -> u64 {
        if self.key != key {
            self.value = None;
            self.error = None;
            self.hash = 0;
            self.key = key.to_string();
        }
        self.loading = true;
        self.hash
    }

    /// Applies an answer for `key`; true when what the views show changed.
    fn finish(&mut self, key: &str, result: Result<Fetch<T>, ApiError>) -> bool {
        if self.key != key {
            return false;
        }
        let was_first = self.is_first_load();
        self.loading = false;
        match result {
            Ok(Fetch::Unchanged) => self.error.take().is_some() || was_first,
            Ok(Fetch::Changed(value, hash)) => {
                self.value = Some(value);
                self.hash = hash;
                self.error = None;
                true
            }
            Err(error) => {
                let text: SharedString = error.to_string().into();
                let changed = was_first || self.error.as_ref() != Some(&text);
                self.error = Some(text);
                changed
            }
        }
    }
}

/// Fetches `path` into the [`Remote`] that `field` selects on `this`, off the main thread.
/// `on_change` runs (and the entity is notified) only when the shown value changed. A newer
/// load of the same field cancels the older one.
pub fn load<V, T>(
    this: &mut V,
    cx: &mut Context<V>,
    client: Arc<Client>,
    path: String,
    field: fn(&mut V) -> &mut Remote<T>,
    on_change: fn(&mut V, &mut Context<V>),
) where
    V: 'static,
    T: DeserializeOwned + Default + Send + Sync + 'static,
{
    let key = path.clone();
    load_bytes(this, cx, key, move || fetch_bytes(&client, &path), field, on_change);
}

/// Like [`load`] for a question that is asked with a body: `key` stands for the path and the body.
pub fn load_bytes<V, T>(
    this: &mut V,
    cx: &mut Context<V>,
    key: String,
    ask: impl FnOnce() -> Result<Vec<u8>, ApiError> + Send + 'static,
    field: fn(&mut V) -> &mut Remote<T>,
    on_change: fn(&mut V, &mut Context<V>),
) where
    V: 'static,
    T: DeserializeOwned + Default + Send + Sync + 'static,
{
    let remote = field(this);
    let previous = remote.begin(&key);
    let first = remote.value.is_none();
    let fetched = cx.background_spawn(async move { parse::<T>(ask()?, previous) });
    field(this).task = Some(cx.spawn(async move |weak, cx| {
        let result = fetched.await;
        weak.update(cx, |this, cx| {
            if field(this).finish(&key, result) {
                on_change(this, cx);
                cx.notify();
            }
        })
        .ok();
    }));
    if first {
        cx.notify();
    }
}

/// The selected project's shared data (one entity per project view).
pub struct ProjectData {
    state: Entity<AppState>,
    /// The project the data belongs to.
    pub project_id: Option<SharedString>,
    /// Its row in `GET projects` when the detail was last asked for.
    summary: Option<Project>,
    /// Background threads (title, review, compaction, …) are listed too.
    pub show_background: bool,
    pub detail: Remote<ProjectDetail>,
    pub commits: Remote<CommitsResponse>,
    commits_wanted: bool,
    /// The sessions of every project.
    pub all: Remote<SessionsResponse>,
    /// The project list `all` was asked for with.
    all_for: Option<Arc<ProjectsResponse>>,
    /// The search shows them as well.
    searching: bool,
    /// Worktree the Changes view shows (set by "Show its changes").
    pub review_worktree: Option<String>,
    /// The fixture list (fixture mode only), kept in `AppState`.
    fixture: Option<Arc<ProjectsResponse>>,
    /// [`AppState::refreshes`] when the fixture list was read last.
    fixture_asked: u32,
    selftest_started: bool,
    _subscriptions: Vec<Subscription>,
}

impl ProjectData {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe(&state, |this, _, cx| this.sync(cx))];
        let mut data = Self {
            state,
            project_id: None,
            summary: None,
            show_background: false,
            detail: Remote::default(),
            commits: Remote::default(),
            commits_wanted: false,
            all: Remote::default(),
            all_for: None,
            searching: false,
            review_worktree: None,
            fixture: None,
            fixture_asked: 0,
            selftest_started: false,
            _subscriptions: subscriptions,
        };
        if fixtures::enabled() {
            data.load_fixtures(cx);
        }
        data.sync(cx);
        data
    }

    fn load_fixtures(&mut self, cx: &mut Context<Self>) {
        self.fixture_asked = self.state.read(cx).refreshes;
        let client = self.state.read(cx).client();
        let task = cx.background_spawn(async move { fetch::<ProjectsResponse>(&client, &projects_path(), 0) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| match result {
                Ok(Fetch::Changed(projects, _)) => {
                    info!(
                        "projects: fixture mode, {} projects from desktop/fixtures/projects",
                        projects.projects.len()
                    );
                    this.fixture = Some(projects);
                    this.keep_fixtures(cx);
                }
                Ok(Fetch::Unchanged) => {}
                Err(error) => info!("projects: fixture mode, but the fixtures did not load: {error}"),
            })
            .ok();
        })
        .detach();
    }

    /// Puts the fixture list back into `AppState` whenever the poll replaced it. The poll's own
    /// fields (`projects_supported`, `projects_error`) are left alone: changing them would make it
    /// ask again on every round instead of once a minute. The views ignore them in fixture mode.
    fn keep_fixtures(&mut self, cx: &mut Context<Self>) {
        // A project was made, named or removed: `AppState::refresh` asks for the list again, and
        // in fixture mode that is this list.
        if fixtures::enabled() && self.fixture.is_some() && self.fixture_asked != self.state.read(cx).refreshes {
            self.load_fixtures(cx);
        }
        let Some(fixture) = self.fixture.clone() else { return };
        if !same(&self.state.read(cx).projects, &Some(fixture.clone())) {
            self.state.update(cx, |s, cx| {
                s.projects = Some(fixture);
                cx.notify();
            });
        }
    }

    /// `ARGUS_DESKTOP_SELFTEST=projects`: open the first project once the list is there.
    fn start_selftest(&mut self, cx: &mut Context<Self>) {
        if !selftest() || self.selftest_started {
            return;
        }
        let first = self.state.read(cx).projects_sorted().first().map(|p| p.id.clone());
        if let Some(id) = first {
            self.selftest_started = true;
            info!("selftest: opening the most recent project");
            self.state.update(cx, |s, cx| {
                s.choose_project(Some(id.into()), cx);
                s.set_repo_tab(RepoTab::Worktrees, cx);
            });
        }
    }

    /// Follows the selection and the project's row in the projects poll.
    fn sync(&mut self, cx: &mut Context<Self>) {
        self.keep_fixtures(cx);
        self.start_selftest(cx);
        self.sync_all(cx);
        let (id, summary) = {
            let state = self.state.read(cx);
            // The repository on the pages of git, else what the sidebar has chosen. A project that
            // is not listed any more counts as none, as everywhere else.
            let asked = state.asked_project().cloned();
            let id = asked.as_ref().map(|project| project.id.clone().into());
            (id.or_else(|| state.chosen_project().cloned()), asked)
        };
        if id != self.project_id {
            self.project_id = id;
            self.summary = summary;
            self.detail.clear();
            self.commits.clear();
            self.review_worktree = None;
            self.reload(cx);
            cx.notify();
        } else if summary != self.summary {
            self.summary = summary;
            debug!("projects: project row changed, refreshing its data");
            self.reload(cx);
        }
        let project = self.project_id.clone();
        let wanted = self.state.update(cx, |s, _| s.take_review_worktree(project.as_ref()));
        if wanted.is_some() {
            self.set_review_worktree(wanted, cx);
        }
    }

    /// Asks for every project's sessions when the project list changed while they are shown.
    fn sync_all(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let shown = state.shows_sessions() || (state.main_window_visible && self.searching);
        let projects = state.projects.clone();
        if shown && projects.is_some() && !same(&projects, &self.all_for) {
            self.all_for = projects;
            self.load_all(cx);
        }
    }

    fn load_all(&mut self, cx: &mut Context<Self>) {
        let client = self.state.read(cx).client();
        load(self, cx, client, sessions_path().into(), |d| &mut d.all, |_, _| {});
    }

    /// The search is open: it looks through every session.
    pub fn set_searching(&mut self, searching: bool, cx: &mut Context<Self>) {
        self.searching = searching;
        self.sync_all(cx);
    }

    /// The sessions of the list column, newest first: those of the selected project, or all.
    pub fn listed(&self) -> Vec<&CodexSession> {
        let sessions = match &self.project_id {
            Some(_) => self.detail.value.as_ref().map(|d| &d.sessions),
            None => self.all.value.as_ref().map(|a| &a.sessions),
        };
        let mut list: Vec<&CodexSession> = sessions
            .into_iter()
            .flatten()
            .filter(|s| !s.archived && (self.show_background || !s.background))
            .collect();
        list.sort_by_key(|s| std::cmp::Reverse(s.updated_at));
        list
    }

    /// Refetches the sessions that are listed, and the chosen project.
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        match self.project_id {
            Some(_) => self.reload(cx),
            None => self.load_all(cx),
        }
    }

    /// Refetches the detail (and the commits once the Branches view wanted them).
    pub fn reload(&mut self, cx: &mut Context<Self>) {
        self.load_detail(cx);
        if self.commits_wanted {
            self.load_commits(cx);
        }
    }

    fn load_detail(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.project_id.clone() else { return };
        let client = self.state.read(cx).client();
        let path = project_path(&id, self.show_background);
        load(self, cx, client, path, |d| &mut d.detail, |_, _| {});
    }

    fn load_commits(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.project_id.clone() else { return };
        let client = self.state.read(cx).client();
        let path = commits_path(&id, COMMITS_LIMIT);
        load(self, cx, client, path, |d| &mut d.commits, |_, _| {});
    }

    /// The Branches view is shown: fetch the commits from now on.
    pub fn want_commits(&mut self, cx: &mut Context<Self>) {
        if !self.commits_wanted {
            self.commits_wanted = true;
            self.load_commits(cx);
        }
    }

    /// Lists background threads too (or not), refetching the detail.
    pub fn set_show_background(&mut self, show: bool, cx: &mut Context<Self>) {
        if self.show_background != show {
            self.show_background = show;
            self.load_detail(cx);
            cx.notify();
        }
    }

    /// Picks the worktree the Changes view shows.
    pub fn set_review_worktree(&mut self, path: Option<String>, cx: &mut Context<Self>) {
        if self.review_worktree != path {
            self.review_worktree = path;
            cx.notify();
        }
    }

    /// Shows a session of the list as a transcript.
    pub fn open_session(&mut self, id: SharedString, cx: &mut Context<Self>) {
        self.state.update(cx, |s, cx| s.read_session(Some(id), cx));
    }

    /// A session that is loaded, of the selected project or of any.
    pub fn session(&self, id: &str) -> Option<&CodexSession> {
        let detail = self.detail.value.iter().flat_map(|d| &d.sessions);
        let all = self.all.value.iter().flat_map(|a| &a.sessions);
        detail.chain(all).find(|s| s.id == id)
    }

    /// A worktree of the loaded detail.
    pub fn worktree(&self, path: &str) -> Option<&Worktree> {
        self.detail.value.as_ref()?.worktrees.iter().find(|w| w.path == path)
    }

    /// The shared state.
    pub fn app_state(&self) -> &Entity<AppState> {
        &self.state
    }
}

/// Whether two optional values are the same allocation.
fn same<T>(a: &Option<Arc<T>>, b: &Option<Arc<T>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b),
        (None, None) => true,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remote_keeps_the_last_good_value_and_reports_changes() {
        let mut remote: Remote<i64> = Remote::default();
        let previous = remote.begin("a");
        assert_eq!(previous, 0);
        assert!(remote.is_first_load());
        assert!(remote.finish("a", Ok(Fetch::Changed(Arc::new(5), 7))));
        assert_eq!(remote.value.as_deref(), Some(&5));
        assert_eq!(remote.begin("a"), 7);
        assert!(!remote.finish("a", Ok(Fetch::Unchanged)), "same bytes do not notify");
        remote.begin("a");
        assert!(remote.finish("a", Err(ApiError::Unreachable("down".into()))));
        assert_eq!(remote.value.as_deref(), Some(&5), "an error keeps the value");
        remote.begin("a");
        assert!(
            !remote.finish("a", Err(ApiError::Unreachable("down".into()))),
            "the same error does not notify again"
        );
        // A late answer for an older key is ignored.
        remote.begin("b");
        assert!(remote.value.is_none());
        assert!(!remote.finish("a", Ok(Fetch::Changed(Arc::new(9), 1))));
    }
}
