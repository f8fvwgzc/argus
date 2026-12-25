//! `AppState`: the one entity every view observes.
//!
//! - **Polling.** `GET status` every 3 s, always (it feeds the menu-bar panel); `GET projects`
//!   every 5 s only while the main window is visible. Each loop is single-flight (the next poll
//!   starts after the previous answer) and can be kicked early with [`AppState::refresh`].
//!   HTTP and JSON parsing run on the background executor.
//! - **Last good snapshot.** A failed poll keeps the previous data and only flips the
//!   connection to [`Connection::Down`]; views show the banner over the stale numbers, like the
//!   web page.
//! - **Notify only on change.** A poll whose response bytes equal the previous ones (ignoring
//!   the `uptime_seconds` counter, see [`content_hash`]) is not parsed and does not notify.
//!   `uptime_seconds()` stays live by adding the time since the snapshot arrived.
//! - **Prefs** live in `~/.argus/desktop.json` ([`Prefs`]); the folder is created only when a
//!   preference is saved, never at startup.
//! - **Where the user is** is one [`Place`] (section, chat, project, session, board, issue, review);
//!   every move goes through [`AppState::go`], so back and forward work everywhere.
//! - **Seen-marks**: a finished project keeps its dot until the user has looked at it.
//!
//! Views read with `state.read(cx)` and act with `state.update(cx, |s, cx| s.select_section(…, cx))`.
//! For one-off API calls use [`AppState::call`], which runs the blocking client off the main
//! thread and returns a `Task` to await in `cx.spawn`.

use std::collections::BTreeMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::StreamExt as _;
use futures::channel::mpsc;
use gpui::{App, AppContext as _, Context, SharedString, Task};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::api::models::{Health, Status, coerce};
use crate::api::projects::{Project, ProjectState, ProjectsResponse, projects_path, session_status};
use crate::api::{self, ApiError, Client};
use crate::cli::{self, DaemonAction, UpdateCheck};
use crate::log::{debug, info};
use crate::theme::{self, Appearance};
use crate::ui::widgets::{DotState, Tone};

/// Status poll period (also while every window is closed: it feeds the menu bar).
pub const STATUS_EVERY: Duration = Duration::from_secs(3);
/// Projects poll period while the main window is visible.
pub const PROJECTS_EVERY: Duration = Duration::from_secs(5);
/// How often an older daemon without the projects API is asked again.
const PROJECTS_RETRY: Duration = Duration::from_secs(60);
/// How often `argus update check` runs.
const UPDATE_EVERY: Duration = Duration::from_secs(6 * 3600);
/// Polls logged at info level after startup (later ones only on change).
const LOUD_POLLS: u64 = 3;
/// How long the window stands still before its frame is saved.
const FRAME_REST: Duration = Duration::from_millis(600);
/// Places kept for going back.
const HISTORY: usize = 50;
/// How long an ok/dim message stays.
const MESSAGE_TTL: Duration = Duration::from_secs(8);

/// The icons of the sidebar's toolbar. Each one shows its own rows in the sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Rail {
    Overview,
    Chat,
    Projects,
    Live,
    Board,
    Reviews,
}

impl Rail {
    /// Every icon, in order (⌘1 to ⌘6). Settings sits at the other end (⌘,) and is a window.
    pub const ALL: [Rail; 6] = [
        Self::Overview,
        Self::Chat,
        Self::Projects,
        Self::Live,
        Self::Board,
        Self::Reviews,
    ];

    /// The sidebar's title and the tooltip.
    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Chat => "Chat",
            Self::Projects => "Projects",
            Self::Live => "Live",
            Self::Board => "Board",
            Self::Reviews => "Code review",
        }
    }

    /// Shortcut shown in the tooltip.
    pub fn shortcut(self) -> &'static str {
        match self {
            Self::Overview => "⌘1",
            Self::Chat => "⌘2",
            Self::Projects => "⌘3",
            Self::Live => "⌘4",
            Self::Board => "⌘5",
            Self::Reviews => "⌘6",
        }
    }
}

/// What the content area shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Section {
    #[default]
    Overview,
    Sessions,
    Savings,
    Rules,
    Cache,
    Folders,
    Replay,
    Prompts,
    Chat,
    Projects,
    Live,
    Board,
    Reviews,
}

impl Section {
    /// Every section.
    pub const ALL: [Section; 13] = [
        Self::Overview,
        Self::Sessions,
        Self::Savings,
        Self::Rules,
        Self::Cache,
        Self::Folders,
        Self::Replay,
        Self::Prompts,
        Self::Chat,
        Self::Projects,
        Self::Live,
        Self::Board,
        Self::Reviews,
    ];

    /// The pages of the Overview icon, in order.
    pub const PAGES: [Section; 8] = [
        Self::Overview,
        Self::Sessions,
        Self::Savings,
        Self::Rules,
        Self::Cache,
        Self::Folders,
        Self::Replay,
        Self::Prompts,
    ];

    /// The icon this section belongs to.
    pub fn rail(self) -> Rail {
        match self {
            Self::Chat => Rail::Chat,
            Self::Projects => Rail::Projects,
            Self::Live => Rail::Live,
            Self::Board => Rail::Board,
            Self::Reviews => Rail::Reviews,
            _ => Rail::Overview,
        }
    }

    /// Stable key for prefs.
    pub fn key(self) -> &'static str {
        match self {
            Self::Overview => "overview",
            Self::Sessions => "sessions",
            Self::Savings => "savings",
            Self::Rules => "rules",
            Self::Cache => "cache",
            Self::Folders => "folders",
            Self::Replay => "replay",
            Self::Prompts => "prompts",
            Self::Chat => "chat",
            Self::Projects => "projects",
            Self::Live => "live",
            Self::Board => "board",
            Self::Reviews => "reviews",
        }
    }

    /// Parses [`Section::key`].
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.key() == key)
    }

    /// Name in lists and in the header.
    pub fn label(self) -> &'static str {
        match self {
            Self::Overview => "Dashboard",
            Self::Sessions => "Sessions",
            Self::Savings => "Savings",
            Self::Rules => "Rules",
            Self::Cache => "Cache",
            Self::Folders => "Folders",
            Self::Replay => "Replay",
            Self::Prompts => "Prompts",
            Self::Chat => "Chat",
            Self::Projects => "Projects",
            Self::Live => "Live",
            Self::Board => "Board",
            Self::Reviews => "Code review",
        }
    }
}

/// The pages of the Settings window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SettingsPage {
    #[default]
    Providers,
    Proxy,
    Codex,
    Review,
    Tokens,
    Appearance,
    Updates,
}

impl SettingsPage {
    /// Every page, in order.
    pub const ALL: [SettingsPage; 7] = [
        Self::Providers,
        Self::Proxy,
        Self::Codex,
        Self::Review,
        Self::Tokens,
        Self::Appearance,
        Self::Updates,
    ];

    /// Name of the page.
    pub fn label(self) -> &'static str {
        match self {
            Self::Providers => "AI providers",
            Self::Proxy => "Proxy",
            Self::Codex => "Codex",
            Self::Review => "Code review",
            Self::Tokens => "Tokens",
            Self::Appearance => "Appearance",
            Self::Updates => "Updates",
        }
    }

    /// The page to open: the one that is asked for, else the one in the open window, else the first.
    fn to_open(asked: Option<Self>, shown: Option<Self>) -> Self {
        asked.or(shown).unwrap_or_default()
    }
}

/// Where the user is: the section and what is open in each of them. Back and forward move
/// between these.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Place {
    pub section: Section,
    /// The page last shown under the Overview icon.
    pub page: Section,
    /// The project whose chats are listed; `None` = every project.
    pub chat_project: Option<SharedString>,
    /// The chat that is read; `None` = the page that starts one.
    pub chat: Option<SharedString>,
    /// The project whose sessions are listed; `None` = the sessions of every project.
    pub project: Option<SharedString>,
    pub project_tab: ProjectTab,
    /// The session that is read.
    pub session: Option<SharedString>,
    /// Which sessions Live lists, and the one that is read.
    pub live_filter: LiveFilter,
    pub live: Option<SharedString>,
    /// The project whose board is shown; `None` = every project.
    pub board: Option<SharedString>,
    pub issue: Option<SharedString>,
    /// The project whose reviews are listed; `None` = every project.
    pub review_project: Option<SharedString>,
    /// The review that is read; `None` = the page that starts one.
    pub review: Option<SharedString>,
}

impl Place {
    /// The page has a list column, shown or not. A view of a project that takes the whole width has none.
    fn has_list(&self) -> bool {
        match self.section.rail() {
            Rail::Projects => self.project.is_none() || self.session.is_some() || !self.project_tab.is_wide(),
            rail => matches!(rail, Rail::Chat | Rail::Live | Rail::Reviews),
        }
    }
}

/// The rows of Live in the sidebar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LiveFilter {
    #[default]
    All,
    Running,
    Waiting,
    Finished,
}

impl LiveFilter {
    /// Every filter, in order.
    pub const ALL: [LiveFilter; 4] = [Self::All, Self::Running, Self::Waiting, Self::Finished];

    /// Name of the row and of the list.
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All live",
            Self::Running => "Running",
            Self::Waiting => "Waiting for you",
            Self::Finished => "Just finished",
        }
    }

    /// Whether a session with this status belongs in it.
    pub fn takes(self, status: &str) -> bool {
        match self {
            Self::All => true,
            Self::Running => status == session_status::RUNNING,
            Self::Waiting => matches!(status, session_status::WAITING | session_status::STALLED),
            Self::Finished => !matches!(
                status,
                session_status::RUNNING | session_status::WAITING | session_status::STALLED
            ),
        }
    }
}

/// The views of a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ProjectTab {
    #[default]
    Worktrees,
    Branches,
    Review,
    /// The databases its files describe.
    Tables,
    /// Its recorded profiles.
    Flame,
}

impl ProjectTab {
    /// Every tab, in order.
    pub const ALL: [ProjectTab; 5] = [Self::Worktrees, Self::Branches, Self::Review, Self::Tables, Self::Flame];

    /// It takes the whole width: the list of sessions is not shown beside it.
    pub fn is_wide(self) -> bool {
        matches!(self, Self::Tables | Self::Flame)
    }

    /// Stable key for prefs.
    pub fn key(self) -> &'static str {
        match self {
            Self::Worktrees => "worktrees",
            Self::Branches => "branches",
            Self::Review => "review",
            Self::Tables => "tables",
            Self::Flame => "flame",
        }
    }

    /// Parses [`ProjectTab::key`].
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == key)
    }

    /// Name of the tab.
    pub fn label(self) -> &'static str {
        match self {
            Self::Worktrees => "Worktrees",
            Self::Branches => "Branches",
            Self::Review => "Review",
            Self::Tables => "Tables",
            Self::Flame => "Flame graph",
        }
    }
}

/// Whether the daemon answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Connection {
    /// No answer yet.
    #[default]
    Connecting,
    Up,
    Down,
}

/// The one global status line (replaces the web page's `say()` into `#msg`).
#[derive(Debug, Clone, PartialEq)]
pub struct Message {
    pub text: SharedString,
    pub tone: Tone,
    pub at: Instant,
}

/// Saved preferences (`~/.argus/desktop.json`). Unknown keys are kept, so an older app never
/// drops a newer app's settings.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Prefs {
    /// Saved as `look`: builds from before the app became white wrote their default ("follow the
    /// system") under `appearance`, which was nobody's choice.
    #[serde(rename = "look")]
    pub appearance: Appearance,
    /// Daemon address; `ARGUS_DAEMON` overrides it, the default is `http://127.0.0.1:8787`.
    pub daemon_url: Option<String>,
    /// Absolute path of the argus CLI, tried before `~/.local/bin/argus`.
    pub cli_path: Option<String>,
    pub section: Option<String>,
    pub project: Option<String>,
    pub project_tab: Option<String>,
    /// The project whose board was open last.
    pub board: Option<String>,
    /// Chat was opened before: the menu bar and the toolbar say when one waits. Until then nobody
    /// asks for chats, since the first question starts Codex.
    pub chats: bool,
    /// The list column is hidden (⌘\).
    pub list_hidden: bool,
    /// The sidebar is hidden (⌘B).
    pub sidebar_hidden: bool,
    /// Frame of the main window: x, y, width, height.
    pub frame: Option<[f32; 4]>,
    /// `"popup"` (default) or `"menu"`: what a left click on the menu-bar icon opens.
    pub panel: Option<String>,
    /// project id -> `last_activity` the user has seen.
    pub seen: BTreeMap<String, i64>,
    #[serde(flatten)]
    pub other: serde_json::Map<String, Value>,
}

impl Prefs {
    /// Where prefs live under `home`: `~/.argus/desktop.json`, or `~/.lge/desktop.json` while an
    /// install from before the rename has not been migrated (creating `~/.argus` early would
    /// make `argus migrate` refuse; the migration moves the whole folder, this file included).
    pub fn path_in(home: &Path) -> PathBuf {
        let argus = home.join(".argus");
        let lge = home.join(".lge");
        if !argus.exists() && lge.is_dir() {
            lge.join("desktop.json")
        } else {
            argus.join("desktop.json")
        }
    }

    /// The prefs file under `$HOME`.
    pub fn path() -> Option<PathBuf> {
        cli::home_dir().map(|home| Self::path_in(&home))
    }

    /// Reads prefs; a missing or unreadable file gives the defaults. Never creates anything.
    pub fn load_from(path: &Path) -> Self {
        match std::fs::read(path) {
            Ok(bytes) => serde_json::from_slice::<Value>(&bytes)
                .map(|v| coerce(&v))
                .unwrap_or_default(),
            Err(_) => Self::default(),
        }
    }

    /// Writes prefs atomically (new file + rename), creating the folder if needed.
    pub fn save_to(&self, path: &Path) -> std::io::Result<()> {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SEQ: AtomicU64 = AtomicU64::new(0);
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension(format!(
            "json.{}.{}.tmp",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let bytes = serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?;
        std::fs::write(&tmp, bytes)?;
        std::fs::rename(&tmp, path).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })
    }
}

/// Result of one status poll, made on the background executor.
enum StatusFetch {
    Unchanged {
        health: Option<Health>,
    },
    Changed {
        snapshot: Box<Snapshot>,
        health: Option<Health>,
    },
    Failed(ApiError),
}

struct Snapshot {
    status: Arc<Status>,
    json: Arc<Value>,
    hash: u64,
}

enum ProjectsFetch {
    Unchanged,
    Changed(Arc<ProjectsResponse>, u64),
    Failed(ApiError),
}

/// App-wide state. One instance, created in `main` and shared with every view.
pub struct AppState {
    client: Arc<Client>,
    /// The user has set the daemon's address: the app looks nowhere else.
    address_is_set: bool,
    /// Answer of `/health` from the last negotiation.
    pub health: Option<Health>,
    /// Last good `status`, typed.
    pub status: Option<Arc<Status>>,
    /// Last good `status`, raw (key order kept, for the session sheet).
    pub status_json: Option<Arc<Value>>,
    /// When the snapshot's bytes arrived.
    pub status_at: Option<Instant>,
    /// Why the last poll failed (`None` while up).
    pub status_error: Option<SharedString>,
    pub connection: Connection,
    /// Phase-2 project list (daemons from v0.1).
    pub projects: Option<Arc<ProjectsResponse>>,
    pub projects_error: Option<SharedString>,
    /// `Some(false)` when the daemon answered "no such endpoint".
    pub projects_supported: Option<bool>,
    /// What the main window shows.
    pub place: Place,
    back: Vec<Place>,
    forward: Vec<Place>,
    pub prefs: Prefs,
    prefs_path: Option<PathBuf>,
    pub main_window_visible: bool,
    /// How often the user, or a change, asked for everything anew.
    pub refreshes: u32,
    /// The page of the Settings window, and whether that window is open.
    pub settings_page: SettingsPage,
    pub settings_open: bool,
    /// The worktree that Review was opened for and does not show yet: its project and its path.
    review_worktree: Option<(SharedString, String)>,
    pub message: Option<Message>,
    /// The daemon action in flight (Start/Stop/Restart buttons show a spinner).
    pub daemon_busy: Option<DaemonAction>,
    /// Last `argus update check` answer.
    pub update: Option<UpdateCheck>,
    status_hash: u64,
    projects_hash: u64,
    projects_checked: Option<Instant>,
    polls: u64,
    /// Status polls without an answer since the last one with it.
    failed_polls: u32,
    status_kick: mpsc::UnboundedSender<()>,
    projects_kick: mpsc::UnboundedSender<()>,
    _status_poll: Task<()>,
    _projects_poll: Task<()>,
    _update_check: Task<()>,
    _message_timer: Option<Task<()>>,
    _prefs_save: Option<Task<()>>,
    _frame_save: Option<Task<()>>,
}

impl AppState {
    /// Loads prefs, picks the daemon address and starts the polls.
    pub fn new(cx: &mut Context<Self>) -> Self {
        let prefs_path = Prefs::path();
        let prefs = prefs_path.as_deref().map(Prefs::load_from).unwrap_or_default();
        let set = std::env::var("ARGUS_DAEMON")
            .ok()
            .or_else(|| std::env::var("LGE_DAEMON").ok())
            .or_else(|| prefs.daemon_url.clone());
        let address_is_set = set.is_some();
        let wanted = set.unwrap_or_else(|| api::DEFAULT_DAEMON.to_string());
        let client = match Client::new(&wanted) {
            Ok(client) => client,
            Err(error) => {
                info!("{error}; using {}", api::DEFAULT_DAEMON);
                Client::new(api::DEFAULT_DAEMON).expect("the default address is valid")
            }
        };
        info!("daemon address {}", client.base());

        let section = prefs.section.as_deref().and_then(Section::from_key).unwrap_or_default();
        let project_tab = prefs
            .project_tab
            .as_deref()
            .and_then(ProjectTab::from_key)
            .unwrap_or_default();
        let place = Place {
            section,
            page: if section.rail() == Rail::Overview {
                section
            } else {
                Section::Overview
            },
            project: prefs.project.clone().map(SharedString::from),
            project_tab,
            board: prefs.board.clone().map(SharedString::from),
            ..Place::default()
        };

        let (status_kick, status_rx) = mpsc::unbounded();
        let (projects_kick, projects_rx) = mpsc::unbounded();
        Self {
            client: Arc::new(client),
            address_is_set,
            health: None,
            status: None,
            status_json: None,
            status_at: None,
            status_error: None,
            connection: Connection::Connecting,
            projects: None,
            projects_error: None,
            projects_supported: None,
            place,
            back: Vec::new(),
            forward: Vec::new(),
            prefs,
            prefs_path,
            main_window_visible: false,
            refreshes: 0,
            settings_page: SettingsPage::default(),
            settings_open: false,
            review_worktree: None,
            message: None,
            daemon_busy: None,
            update: None,
            status_hash: 0,
            projects_hash: 0,
            projects_checked: None,
            polls: 0,
            failed_polls: 0,
            status_kick,
            projects_kick,
            _status_poll: Self::spawn_status_poll(status_rx, cx),
            _projects_poll: Self::spawn_projects_poll(projects_rx, cx),
            _update_check: Self::spawn_update_check(cx),
            _message_timer: None,
            _prefs_save: None,
            _frame_save: None,
        }
    }

    // ---------------------------------------------------------------- reads

    /// The shared HTTP client (blocking: use it on the background executor).
    pub fn client(&self) -> Arc<Client> {
        self.client.clone()
    }

    /// True when the last poll succeeded.
    pub fn is_up(&self) -> bool {
        self.connection == Connection::Up
    }

    /// Daemon version from the last snapshot or `/health`.
    pub fn version(&self) -> Option<SharedString> {
        self.status
            .as_ref()
            .map(|s| s.version.clone())
            .filter(|v| !v.is_empty())
            .or_else(|| self.health.as_ref().and_then(|h| h.version.clone()))
            .map(SharedString::from)
    }

    /// Daemon uptime, kept live between snapshots.
    pub fn uptime_seconds(&self) -> Option<i64> {
        let status = self.status.as_ref()?;
        let since = self.status_at.map_or(0, |at| at.elapsed().as_secs() as i64);
        Some(status.uptime_seconds + if self.is_up() { since } else { 0 })
    }

    /// The configured CLI path from prefs.
    pub fn cli_path(&self) -> Option<PathBuf> {
        self.prefs
            .cli_path
            .as_ref()
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
    }

    /// Projects, most recently active first; projects whose folder no longer exists (often Codex
    /// runs in temporary folders) come after every project that is still on disk.
    pub fn projects_sorted(&self) -> Vec<&Project> {
        let mut list: Vec<&Project> = self
            .projects
            .as_ref()
            .map(|p| p.projects.iter().collect())
            .unwrap_or_default();
        sort_projects(&mut list);
        list
    }

    /// The project with this id.
    pub fn project(&self, id: &str) -> Option<&Project> {
        self.projects.as_ref()?.projects.iter().find(|p| p.id == id)
    }

    /// The project whose board is open; none shows the board of all. One that was open the last
    /// time and is gone since counts as none.
    pub fn board_project(&self) -> Option<&SharedString> {
        let open = self.place.board.as_ref()?;
        (self.projects.is_none() || self.project(open).is_some()).then_some(open)
    }

    /// The selected project, if it is still listed.
    pub fn current_project(&self) -> Option<&Project> {
        self.project(self.place.project.as_ref()?)
    }

    /// The dot of a project, with seen-marks applied (finished turns idle once seen).
    pub fn project_dot(&self, project: &Project) -> DotState {
        match project.state() {
            ProjectState::Finished
                if self
                    .prefs
                    .seen
                    .get(&project.id)
                    .is_some_and(|seen| *seen >= project.last_activity) =>
            {
                DotState::Idle
            }
            state => state.into(),
        }
    }

    /// Run a blocking API call on the background executor:
    /// `let task = state.read(cx).call(cx, |c| c.post::<AddedRepo>(api::REPOS, &body));`
    pub fn call<T, F>(&self, cx: &App, f: F) -> Task<Result<T, ApiError>>
    where
        T: Send + 'static,
        F: FnOnce(&Client) -> Result<T, ApiError> + Send + 'static,
    {
        let client = self.client.clone();
        cx.background_spawn(async move { f(&client) })
    }

    // ---------------------------------------------------------------- actions

    /// Polls status (and projects, when visible) now instead of waiting for the timer. A page that asks for
    /// its own data sees it in [`AppState::refreshes`].
    pub fn refresh(&mut self, cx: &mut Context<Self>) {
        let _ = self.status_kick.unbounded_send(());
        let _ = self.projects_kick.unbounded_send(());
        self.refreshes += 1;
        cx.notify();
    }

    /// The daemon's address when the user has set it.
    pub fn set_address(&self) -> Option<String> {
        self.address_is_set.then(|| self.client.base())
    }

    /// Goes on at the address the engine says it has, unless the user has set one. True when that is
    /// another one than before.
    pub fn follow(&mut self, url: &str) -> bool {
        let moved = !self.address_is_set && self.client.move_to(url);
        if moved {
            info!("the engine is at {}", self.client.base());
        }
        moved
    }

    /// Asks the engine where it is: an install that found it on another port left it there.
    fn look_for_engine(&self, cx: &mut Context<Self>) {
        if self.address_is_set {
            return;
        }
        let status = cli::spawn::<cli::DaemonStatus>(cx, self.cli_path(), vec!["daemon".into(), "status".into()]);
        cx.spawn(async move |this, cx| {
            if let Ok(status) = status.await {
                this.update(cx, |s, cx| {
                    if s.follow(&status.url) {
                        s.refresh(cx);
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    /// Shows a message in the global status line. Ok and dim messages fade after a few seconds.
    pub fn say(&mut self, text: impl Into<SharedString>, tone: Tone, cx: &mut Context<Self>) {
        let message = Message {
            text: text.into(),
            tone,
            at: Instant::now(),
        };
        self.message = Some(message.clone());
        self._message_timer = matches!(tone, Tone::Ok | Tone::Dim | Tone::Neutral).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(MESSAGE_TTL).await;
                this.update(cx, |state, cx| state.take_back(message.at, cx)).ok();
            })
        });
        cx.notify();
    }

    /// Hides the message of this time, unless another one took its place.
    pub fn take_back(&mut self, at: Instant, cx: &mut Context<Self>) {
        if self.message.as_ref().is_some_and(|m| m.at == at) {
            self.clear_message(cx);
        }
    }

    /// Hides the status line.
    pub fn clear_message(&mut self, cx: &mut Context<Self>) {
        if self.message.take().is_some() {
            cx.notify();
        }
    }

    /// Moves to another place and remembers the one left behind for [`AppState::go_back`].
    pub fn go(&mut self, change: impl FnOnce(&mut Place), cx: &mut Context<Self>) {
        let mut next = self.place.clone();
        change(&mut next);
        if next.section.rail() == Rail::Overview {
            next.page = next.section;
        }
        if next == self.place {
            return;
        }
        self.back.push(std::mem::replace(&mut self.place, next));
        if self.back.len() > HISTORY {
            self.back.remove(0);
        }
        self.forward.clear();
        self.arrived(cx);
    }

    /// Where [`AppState::go_back`] leads.
    pub fn back_to(&self) -> Option<&Place> {
        self.back.last()
    }

    /// Where [`AppState::go_forward`] leads; there is such a place after going back.
    pub fn forward_to(&self) -> Option<&Place> {
        self.forward.last()
    }

    /// The place before this one.
    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        if let Some(place) = self.back.pop() {
            self.forward.push(std::mem::replace(&mut self.place, place));
            self.arrived(cx);
        }
    }

    /// Undoes [`AppState::go_back`].
    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        if let Some(place) = self.forward.pop() {
            self.back.push(std::mem::replace(&mut self.place, place));
            self.arrived(cx);
        }
    }

    /// Saves where the user is and lets the views follow.
    fn arrived(&mut self, cx: &mut Context<Self>) {
        let place = &self.place;
        self.prefs.section = Some(place.section.key().to_string());
        self.prefs.project = place.project.as_ref().map(|p| p.to_string());
        self.prefs.project_tab = Some(place.project_tab.key().to_string());
        self.prefs.board = place.board.as_ref().map(|p| p.to_string());
        self.prefs.chats |= place.section == Section::Chat;
        self.save_prefs(cx);
        cx.notify();
    }

    /// Shows a section.
    pub fn select_section(&mut self, section: Section, cx: &mut Context<Self>) {
        self.go(|place| place.section = section, cx);
    }

    /// A click on an icon of the toolbar: what was open under it last.
    pub fn select_rail(&mut self, rail: Rail, cx: &mut Context<Self>) {
        self.go(
            |place| {
                place.section = match rail {
                    Rail::Overview => place.page,
                    Rail::Chat => Section::Chat,
                    Rail::Projects => Section::Projects,
                    Rail::Live => Section::Live,
                    Rail::Board => Section::Board,
                    Rail::Reviews => Section::Reviews,
                }
            },
            cx,
        );
    }

    /// Opens a chat. The list goes on with every project unless the chat is of the one it shows.
    pub fn open_chat(&mut self, id: impl Into<SharedString>, project: Option<&str>, cx: &mut Context<Self>) {
        let id = id.into();
        self.go(
            |place| {
                place.section = Section::Chat;
                if place.chat_project.as_deref() != project {
                    place.chat_project = None;
                }
                place.chat = Some(id);
            },
            cx,
        );
    }

    /// Shows the page that starts a chat.
    pub fn new_chat(&mut self, cx: &mut Context<Self>) {
        self.go(
            |place| {
                place.section = Section::Chat;
                place.chat = None;
            },
            cx,
        );
    }

    /// Opens the Settings window on a page, or brings it to the front.
    pub fn select_settings(&mut self, page: impl Into<Option<SettingsPage>>, cx: &mut Context<Self>) {
        let shown = self.settings_open.then_some(self.settings_page);
        self.show_settings_page(SettingsPage::to_open(page.into(), shown), cx);
        cx.defer(crate::app::open_settings_window);
    }

    /// Changes the page of the Settings window.
    pub fn show_settings_page(&mut self, page: SettingsPage, cx: &mut Context<Self>) {
        if self.settings_page != page {
            self.settings_page = page;
            self.ask_projects();
            cx.notify();
        }
    }

    /// Called by `app` when the Settings window opens or closes.
    pub fn set_settings_open(&mut self, open: bool, cx: &mut Context<Self>) {
        if self.settings_open != open {
            self.settings_open = open;
            self.ask_projects();
            cx.notify();
        }
    }

    /// The main window is there, or the page of Settings whose rules name projects.
    fn shows_projects(&self) -> bool {
        self.main_window_visible || (self.settings_open && self.settings_page == SettingsPage::Providers)
    }

    /// Wakes the projects poll when something shows them.
    fn ask_projects(&self) {
        if self.shows_projects() {
            let _ = self.projects_kick.unbounded_send(());
        }
    }

    /// Opens a project (switches to the Projects section) and marks it seen.
    pub fn select_project(&mut self, id: impl Into<SharedString>, cx: &mut Context<Self>) {
        let id = id.into();
        self.mark_seen_quiet(&id);
        self.go(
            |place| {
                place.section = Section::Projects;
                place.project = Some(id);
                place.session = None;
            },
            cx,
        );
        let _ = self.projects_kick.unbounded_send(());
    }

    /// Opens a session of a project as a transcript.
    pub fn select_session(&mut self, project: SharedString, session: SharedString, cx: &mut Context<Self>) {
        self.go(
            |place| {
                place.section = Section::Projects;
                place.project = Some(project);
                place.session = Some(session);
            },
            cx,
        );
    }

    /// Shows the changes in a worktree of a project. Without one, Review finds the first that has any.
    pub fn show_review(&mut self, project: impl Into<SharedString>, worktree: Option<String>, cx: &mut Context<Self>) {
        let project = project.into();
        self.review_worktree = worktree.map(|path| (project.clone(), path));
        self.go(
            |place| {
                place.section = Section::Projects;
                place.project = Some(project);
                place.session = None;
                place.project_tab = ProjectTab::Review;
            },
            cx,
        );
        // The place can be the same as before.
        cx.notify();
    }

    /// The worktree that Review was opened for, once, when `project` is the one that is open.
    pub fn take_review_worktree(&mut self, project: Option<&SharedString>) -> Option<String> {
        self.review_worktree
            .take_if(|(wanted, _)| Some(&*wanted) == project)
            .map(|(_, path)| path)
    }

    /// Lists the sessions of every project.
    pub fn select_all_sessions(&mut self, cx: &mut Context<Self>) {
        self.go(
            |place| {
                place.section = Section::Projects;
                place.project = None;
                place.session = None;
            },
            cx,
        );
    }

    /// Reads a session of the list that is shown.
    pub fn read_session(&mut self, session: Option<SharedString>, cx: &mut Context<Self>) {
        self.go(|place| place.session = session, cx);
    }

    /// Switches the tab of the project view.
    pub fn set_project_tab(&mut self, tab: ProjectTab, cx: &mut Context<Self>) {
        self.go(|place| place.project_tab = tab, cx);
    }

    /// Remembers the main window's frame; saved once the window has rested for a moment.
    pub fn set_frame(&mut self, frame: [f32; 4], cx: &mut Context<Self>) {
        if self.prefs.frame == Some(frame) {
            return;
        }
        self.prefs.frame = Some(frame);
        self._frame_save = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FRAME_REST).await;
            this.update(cx, |state, cx| state.save_prefs(cx)).ok();
        }));
    }

    /// The page has a list column, and it is shown.
    pub fn shows_list(&self) -> bool {
        self.place.has_list() && !self.prefs.list_hidden
    }

    /// A column stands left of the page: its list, or the details of the open issue.
    pub fn has_first_column(&self) -> bool {
        self.shows_list() || (self.place.section == Section::Board && self.place.issue.is_some())
    }

    /// Shows or hides the sidebar.
    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.update_prefs(|prefs| prefs.sidebar_hidden = !prefs.sidebar_hidden, cx);
    }

    /// Shows or hides the list column.
    pub fn toggle_list(&mut self, cx: &mut Context<Self>) {
        self.update_prefs(|prefs| prefs.list_hidden = !prefs.list_hidden, cx);
    }

    /// Marks a project's current activity as seen; false when it already was.
    fn mark_seen_quiet(&mut self, id: &str) -> bool {
        let Some(last) = self.project(id).map(|p| p.last_activity) else {
            return false;
        };
        let seen = self.prefs.seen.entry(id.to_string()).or_default();
        if *seen >= last {
            return false;
        }
        *seen = last;
        true
    }

    /// Called by `main` when the main window opens, closes, hides or shows.
    pub fn set_main_window_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        if self.main_window_visible == visible {
            return;
        }
        self.main_window_visible = visible;
        debug!(
            "main window {}",
            if visible {
                "visible: projects poll on"
            } else {
                "hidden: projects poll off"
            }
        );
        self.ask_projects();
        cx.notify();
    }

    /// Changes light/dark/system and saves it.
    pub fn set_appearance(&mut self, appearance: Appearance, cx: &mut Context<Self>) {
        self.prefs.appearance = appearance;
        self.save_prefs(cx);
        theme::set_appearance(appearance, cx);
        cx.notify();
    }

    /// Edits prefs and saves them (in the background).
    pub fn update_prefs(&mut self, edit: impl FnOnce(&mut Prefs), cx: &mut Context<Self>) {
        edit(&mut self.prefs);
        self.save_prefs(cx);
        cx.notify();
    }

    /// Runs `argus daemon <action>`; the result goes to the status line, then status is re-polled.
    pub fn daemon_action(&mut self, action: DaemonAction, cx: &mut Context<Self>) {
        if self.daemon_busy.is_some() {
            return;
        }
        info!("running `argus daemon {}`", action.word());
        self.daemon_busy = Some(action);
        cx.notify();
        let task = cli::daemon(cx, self.cli_path(), action);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |state, cx| {
                state.daemon_busy = None;
                match result {
                    Ok(answer) => {
                        state.follow(&answer.url);
                        let text = answer.message.clone().filter(|m| !m.is_empty()).unwrap_or_else(|| {
                            if answer.running {
                                "Argus is running.".into()
                            } else {
                                "Argus is stopped.".into()
                            }
                        });
                        state.say(text, Tone::Ok, cx);
                    }
                    Err(error) => {
                        info!("`argus daemon {}` failed: {error}", action.word());
                        state.say(error.to_string(), Tone::Bad, cx);
                    }
                }
                state.client.forget_prefix();
                state.refresh(cx);
            })
            .ok();
        })
        .detach();
    }

    fn save_prefs(&mut self, cx: &mut Context<Self>) {
        let Some(path) = self.prefs_path.clone() else { return };
        let prefs = self.prefs.clone();
        self._prefs_save = Some(cx.background_spawn(async move {
            if let Err(error) = prefs.save_to(&path) {
                info!("could not save preferences to {}: {error}", path.display());
            }
        }));
    }

    // ---------------------------------------------------------------- polling

    fn spawn_status_poll(mut kick: mpsc::UnboundedReceiver<()>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                let Ok((client, previous)) = this.update(cx, |s, _| (s.client.clone(), s.status_hash)) else {
                    break;
                };
                let started = Instant::now();
                let fetch = cx
                    .background_spawn(async move { fetch_status(&client, previous) })
                    .await;
                if this
                    .update(cx, |s, cx| s.apply_status(fetch, started.elapsed(), cx))
                    .is_err()
                {
                    break;
                }
                let timer = pin!(cx.background_executor().timer(STATUS_EVERY));
                let kicked = pin!(kick.next());
                futures::future::select(timer, kicked).await;
                while kick.try_recv().is_ok() {}
            }
        })
    }

    fn apply_status(&mut self, fetch: StatusFetch, took: Duration, cx: &mut Context<Self>) {
        self.polls += 1;
        let poll = self.polls;
        let ms = took.as_millis();
        let loud = poll <= LOUD_POLLS;
        match fetch {
            StatusFetch::Unchanged { health } => {
                let changed = self.connection != Connection::Up || health.is_some() && health != self.health;
                if let Some(health) = health {
                    self.health = Some(health);
                }
                self.mark_up();
                let (version, sessions) = self.summary();
                if loud {
                    info!("status poll #{poll} ok in {ms} ms: unchanged (version {version}, {sessions} sessions)");
                } else {
                    debug!("status poll #{poll} ok in {ms} ms: unchanged");
                }
                if changed {
                    cx.notify();
                }
            }
            StatusFetch::Changed { snapshot, health } => {
                if let Some(health) = health {
                    self.health = Some(health);
                }
                self.mark_up();
                self.status_hash = snapshot.hash;
                self.status = Some(snapshot.status);
                self.status_json = Some(snapshot.json);
                self.status_at = Some(Instant::now());
                let (version, sessions) = self.summary();
                let repos = self.status.as_ref().map_or(0, |s| s.repos.len());
                let prefix = self.client.prefix().unwrap_or_default();
                if loud {
                    info!(
                        "status poll #{poll} ok in {ms} ms: parsed version {version}, {sessions} sessions, {repos} folders (api {prefix})"
                    );
                } else {
                    debug!("status poll #{poll} ok in {ms} ms: changed, version {version}, {sessions} sessions");
                }
                cx.notify();
            }
            StatusFetch::Failed(error) => {
                let text: SharedString = error.to_string().into();
                let changed = self.connection != Connection::Down || self.status_error.as_ref() != Some(&text);
                if self.connection != Connection::Down || loud {
                    info!("status poll #{poll} failed in {ms} ms: {error:?}");
                } else {
                    debug!("status poll #{poll} failed in {ms} ms: {error:?}");
                }
                self.failed_polls += 1;
                if asks_where(self.failed_polls) {
                    self.look_for_engine(cx);
                }
                self.connection = Connection::Down;
                self.status_error = Some(text);
                // Parse the next answer even if it looks the same: a restarted daemon has a new
                // uptime, which the content hash ignores.
                self.status_hash = 0;
                // Ask /health again next time: a restarted daemon may be another version.
                self.client.forget_prefix();
                if changed {
                    cx.notify();
                }
            }
        }
    }

    /// The daemon answered: clears the error and wakes the projects poll after an outage.
    fn mark_up(&mut self) {
        if self.connection != Connection::Up {
            if self.connection == Connection::Down {
                info!("daemon is up again");
            }
            let _ = self.projects_kick.unbounded_send(());
        }
        self.connection = Connection::Up;
        self.status_error = None;
        self.failed_polls = 0;
    }

    fn summary(&self) -> (String, usize) {
        let version = self.version().map(|v| v.to_string()).unwrap_or_else(|| "?".into());
        let sessions = self.status.as_ref().map_or(0, |s| s.sessions.len());
        (version, sessions)
    }

    fn spawn_projects_poll(mut kick: mpsc::UnboundedReceiver<()>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            loop {
                let Ok(plan) = this.update(cx, |s, _| s.projects_plan()) else {
                    break;
                };
                match plan {
                    ProjectsPlan::Sleep => {
                        // Hidden window or daemon down: no work until something kicks us.
                        if kick.next().await.is_none() {
                            break;
                        }
                        continue;
                    }
                    ProjectsPlan::Wait => {}
                    ProjectsPlan::Fetch(client, previous) => {
                        let fetch = cx
                            .background_spawn(async move { fetch_projects(&client, previous) })
                            .await;
                        if this.update(cx, |s, cx| s.apply_projects(fetch, cx)).is_err() {
                            break;
                        }
                    }
                }
                let timer = pin!(cx.background_executor().timer(PROJECTS_EVERY));
                let kicked = pin!(kick.next());
                futures::future::select(timer, kicked).await;
                while kick.try_recv().is_ok() {}
            }
        })
    }

    fn projects_plan(&self) -> ProjectsPlan {
        if !self.shows_projects() || self.connection != Connection::Up {
            return ProjectsPlan::Sleep;
        }
        if self.projects_supported == Some(false)
            && self.projects_checked.is_some_and(|at| at.elapsed() < PROJECTS_RETRY)
        {
            return ProjectsPlan::Wait;
        }
        ProjectsPlan::Fetch(self.client.clone(), self.projects_hash)
    }

    fn apply_projects(&mut self, fetch: ProjectsFetch, cx: &mut Context<Self>) {
        self.projects_checked = Some(Instant::now());
        match fetch {
            ProjectsFetch::Unchanged => {}
            ProjectsFetch::Changed(projects, hash) => {
                if self.projects_supported != Some(true) {
                    info!("projects API available: {} projects", projects.projects.len());
                }
                self.projects_supported = Some(true);
                self.projects_hash = hash;
                self.projects = Some(projects);
                self.projects_error = None;
                cx.notify();
            }
            ProjectsFetch::Failed(error) if error.is_missing_endpoint() => {
                if self.projects_supported != Some(false) {
                    info!(
                        "projects API not available on daemon {} (phase 2 needs v0.1); asking again every {} s",
                        self.version().unwrap_or_default(),
                        PROJECTS_RETRY.as_secs()
                    );
                    self.projects_supported = Some(false);
                    self.projects = None;
                    self.projects_hash = 0;
                    cx.notify();
                }
            }
            ProjectsFetch::Failed(error) => {
                let text: SharedString = error.to_string().into();
                if self.projects_error.as_ref() != Some(&text) {
                    debug!("projects poll failed: {error:?}");
                    self.projects_error = Some(text);
                    cx.notify();
                }
            }
        }
    }

    fn spawn_update_check(cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(5)).await;
            loop {
                let Ok(task) = this.update(cx, |s, cx| cli::update_check(cx, s.cli_path())) else {
                    break;
                };
                let result = task.await;
                let updated = this.update(cx, |state, cx| match result {
                    Ok(check) => {
                        if check.available {
                            info!(
                                "update available: {} -> {}",
                                check.current,
                                check.latest.clone().unwrap_or_default()
                            );
                        }
                        if state.update.as_ref() != Some(&check) {
                            state.update = Some(check);
                            cx.notify();
                        }
                    }
                    Err(error) => debug!("update check skipped: {error}"),
                });
                if updated.is_err() {
                    break;
                }
                cx.background_executor().timer(UPDATE_EVERY).await;
            }
        })
    }
}

enum ProjectsPlan {
    Sleep,
    Wait,
    Fetch(Arc<Client>, u64),
}

/// One status poll: negotiate if needed, fetch, and parse only when the content changed.
fn fetch_status(client: &Client, previous: u64) -> StatusFetch {
    let health = if client.prefix().is_none() {
        match client.health() {
            Ok(health) => Some(health),
            Err(error) => return StatusFetch::Failed(error),
        }
    } else {
        None
    };
    let bytes = match client.get_bytes(api::STATUS) {
        Ok(bytes) => bytes,
        Err(error) => return StatusFetch::Failed(error),
    };
    let hash = content_hash(&bytes);
    if hash == previous {
        return StatusFetch::Unchanged { health };
    }
    let json: Value = match serde_json::from_slice(&bytes) {
        Ok(json) => json,
        Err(error) => return StatusFetch::Failed(ApiError::Decode(error.to_string())),
    };
    let status: Status = coerce(&json);
    StatusFetch::Changed {
        snapshot: Box::new(Snapshot {
            status: Arc::new(status),
            json: Arc::new(json),
            hash,
        }),
        health,
    }
}

fn fetch_projects(client: &Client, previous: u64) -> ProjectsFetch {
    let bytes = match client.get_bytes(&projects_path()) {
        Ok(bytes) => bytes,
        Err(error) => return ProjectsFetch::Failed(error),
    };
    let hash = content_hash(&bytes);
    if hash == previous {
        return ProjectsFetch::Unchanged;
    }
    match serde_json::from_slice::<Value>(&bytes) {
        Ok(json) => ProjectsFetch::Changed(Arc::new(coerce(&json)), hash),
        Err(error) => ProjectsFetch::Failed(ApiError::Decode(error.to_string())),
    }
}

/// Hash of a response body that ignores the value of `"uptime_seconds"` (it changes every
/// second, so it alone would make every poll look new). Never 0, so 0 means "nothing yet".
pub fn content_hash(bytes: &[u8]) -> u64 {
    const KEY: &[u8] = b"\"uptime_seconds\":";
    let mut hasher = DefaultHasher::new();
    match bytes.windows(KEY.len()).position(|w| w == KEY) {
        Some(at) => {
            let mut end = at + KEY.len();
            while end < bytes.len() && (bytes[end].is_ascii_digit() || matches!(bytes[end], b' ' | b'.' | b'-')) {
                end += 1;
            }
            bytes[..at + KEY.len()].hash(&mut hasher);
            bytes[end..].hash(&mut hasher);
        }
        None => bytes.hash(&mut hasher),
    }
    hasher.finish().max(1)
}

/// Whether to ask the engine where it is after so many polls without an answer. The second time, as
/// one that moves to another port names the old one until it has started there; then once a minute.
fn asks_where(failed_polls: u32) -> bool {
    failed_polls <= 2 || failed_polls.is_multiple_of(20)
}

/// Sidebar and panel order of projects: present folders first, then most recent activity, then name.
fn sort_projects(list: &mut [&Project]) {
    list.sort_by(|a, b| {
        a.missing
            .cmp(&b.missing)
            .then_with(|| b.last_activity.cmp(&a.last_activity))
            .then_with(|| a.name.cmp(&b.name))
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tab_of_a_project_is_kept_by_its_key_and_two_take_the_whole_width() {
        for tab in ProjectTab::ALL {
            assert_eq!(ProjectTab::from_key(tab.key()), Some(tab));
        }
        let wide: Vec<&str> = ProjectTab::ALL
            .into_iter()
            .filter(|t| t.is_wide())
            .map(ProjectTab::label)
            .collect();
        assert_eq!(wide, ["Tables", "Flame graph"]);
        let place = |project: Option<&str>, session: Option<&str>, project_tab| Place {
            section: Section::Projects,
            project: project.map(|p| p.to_string().into()),
            session: session.map(|s| s.to_string().into()),
            project_tab,
            ..Place::default()
        };
        assert!(place(Some("p"), None, ProjectTab::Review).has_list());
        assert!(!place(Some("p"), None, ProjectTab::Tables).has_list());
        // A session that is read, and the sessions of every project, need their list on any tab.
        assert!(place(Some("p"), Some("s"), ProjectTab::Tables).has_list());
        assert!(place(None, None, ProjectTab::Flame).has_list());
        let overview = Place::default();
        assert!(!overview.has_list());
        let chat = Place {
            section: Section::Chat,
            ..Place::default()
        };
        assert!(chat.has_list());
    }

    #[test]
    fn settings_open_on_the_first_page_unless_one_is_asked_for() {
        let first = SettingsPage::ALL[0];
        assert_eq!(first, SettingsPage::Providers);
        assert_eq!(SettingsPage::to_open(None, None), first);
        let updates = Some(SettingsPage::Updates);
        assert_eq!(SettingsPage::to_open(updates, None), SettingsPage::Updates);
        assert_eq!(
            SettingsPage::to_open(None, updates),
            SettingsPage::Updates,
            "an open window keeps its page"
        );
        assert_eq!(
            SettingsPage::to_open(Some(SettingsPage::Review), updates),
            SettingsPage::Review
        );
    }

    #[test]
    fn all_who_share_the_client_go_where_the_engine_is() {
        let client = Arc::new(Client::new(api::DEFAULT_DAEMON).unwrap());
        let of_a_page = client.clone();
        assert!(!client.move_to(api::DEFAULT_DAEMON));
        for unsaid in ["", "http://example.com:8787"] {
            assert!(!client.move_to(unsaid), "{unsaid}");
        }
        assert_eq!(of_a_page.base(), api::DEFAULT_DAEMON);
        assert!(client.move_to("http://127.0.0.1:8788/"));
        assert_eq!(of_a_page.base(), "http://127.0.0.1:8788");
    }

    #[test]
    fn the_engine_is_asked_where_it_is_more_than_once() {
        let asked: Vec<u32> = (1..=60).filter(|n| asks_where(*n)).collect();
        assert_eq!(asked, [1, 2, 20, 40, 60]);
    }

    #[test]
    fn projects_on_disk_come_before_missing_ones() {
        let project = |name: &str, last_activity: i64, missing: bool| Project {
            name: name.into(),
            last_activity,
            missing,
            ..Project::default()
        };
        let (gone, old, new, tie) = (
            project("tmp-run", 300, true),
            project("repo-b", 100, false),
            project("repo-a", 200, false),
            project("repo-c", 100, false),
        );
        let mut list = vec![&gone, &old, &new, &tie];
        sort_projects(&mut list);
        let names: Vec<&str> = list.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["repo-a", "repo-b", "repo-c", "tmp-run"]);
    }

    #[test]
    fn content_hash_ignores_uptime_only() {
        let a = br#"{"version":"0.0.20","uptime_seconds":15996,"listen":"127.0.0.1:8787"}"#;
        let b = br#"{"version":"0.0.20","uptime_seconds":16002,"listen":"127.0.0.1:8787"}"#;
        let c = br#"{"version":"0.0.21","uptime_seconds":16002,"listen":"127.0.0.1:8787"}"#;
        assert_eq!(content_hash(a), content_hash(b));
        assert_ne!(content_hash(b), content_hash(c));
        assert_ne!(content_hash(b"{}"), 0);
    }

    fn temp_home(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("argus-desktop-prefs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn prefs_round_trip_and_keep_unknown_keys() {
        let home = temp_home("roundtrip");
        let path = Prefs::path_in(&home);
        assert_eq!(path, home.join(".argus/desktop.json"));
        assert!(
            !home.join(".argus").exists(),
            "computing the path must not create the folder"
        );
        assert_eq!(Prefs::load_from(&path), Prefs::default());
        assert!(!home.join(".argus").exists(), "loading must not create the folder");

        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, br#"{"look":"dark","seen":{"p1":5},"from_newer_app":[1,2]}"#).unwrap();
        let mut prefs = Prefs::load_from(&path);
        assert_eq!(prefs.appearance, Appearance::Dark);
        assert_eq!(prefs.seen.get("p1"), Some(&5));
        prefs.section = Some("rules".into());
        prefs.save_to(&path).unwrap();
        let again = Prefs::load_from(&path);
        assert_eq!(again.section.as_deref(), Some("rules"));
        assert_eq!(again.other.get("from_newer_app"), Some(&serde_json::json!([1, 2])));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn prefs_stay_in_the_old_folder_until_migration() {
        let home = temp_home("legacy");
        std::fs::create_dir_all(home.join(".lge")).unwrap();
        assert_eq!(Prefs::path_in(&home), home.join(".lge/desktop.json"));
        std::fs::create_dir_all(home.join(".argus")).unwrap();
        assert_eq!(Prefs::path_in(&home), home.join(".argus/desktop.json"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn broken_prefs_read_as_defaults() {
        let home = temp_home("broken");
        let path = home.join("desktop.json");
        std::fs::write(&path, b"{not json").unwrap();
        assert_eq!(Prefs::load_from(&path), Prefs::default());
        std::fs::write(&path, br#"{"look":"purple","seen":"nope"}"#).unwrap();
        let prefs = Prefs::load_from(&path);
        assert_eq!(prefs, Prefs::default());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn section_and_tab_keys_round_trip() {
        for section in Section::ALL {
            assert_eq!(Section::from_key(section.key()), Some(section));
        }
        for tab in ProjectTab::ALL {
            assert_eq!(ProjectTab::from_key(tab.key()), Some(tab));
        }
        assert_eq!(Section::from_key("nope"), None);
    }
}
