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
//! - **Where the user is** is one [`Place`]: the icon of the rail (Projects, Repository, Dashboard,
//!   Workspaces, Settings), ONE project for the first two, and what is open of it (its board or an
//!   issue, a chat, a session, a live session, a review, a view of its repository), and one
//!   workspace with the part of it that is shown. Every move goes through [`AppState::go`], so
//!   back and forward work everywhere, Settings included.
//! - **Who asks the engine when** follows from the place: each page asks one of the
//!   `shows_…` questions of [`AppState`] ([`AppState::shows_board`] and its neighbours).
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
use crate::api::workspace::Of;
use crate::api::{self, ApiError, Client};
use crate::cli::{self, DaemonAction, UpdateCheck};
use crate::log::{debug, info};
use crate::scope::{Known, Scope};
use crate::theme::{self, Appearance};
use crate::ui::overlay::{NOTICE_STAYS, goes_by_itself};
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

/// The places of the rail at the left edge of the window. Each one shows its own rows in the
/// sidebar next to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Rail {
    /// What Argus measured: the eight pages of numbers.
    Dashboard,
    /// The folders the user opened, with everything of them: issues, chats, reviews, and the
    /// repositories in them with their changes, branches, worktrees, tables and flame graphs.
    Projects,
    /// The workspaces this computer shares with teammates: their chat, branches, repositories and
    /// people.
    Workspaces,
    Settings,
}

impl Rail {
    /// Every place, in order: ⌘1 to ⌘3, then Settings (⌘,).
    pub const ALL: [Rail; 4] = [Self::Dashboard, Self::Projects, Self::Workspaces, Self::Settings];

    /// The places at the top of the rail. Settings stands at its foot.
    pub const TOP: [Rail; 3] = [Self::Dashboard, Self::Projects, Self::Workspaces];

    /// The name under the icon, and the sidebar's title.
    pub fn label(self) -> &'static str {
        match self {
            Self::Dashboard => "Dashboard",
            Self::Projects => "Projects",
            Self::Workspaces => "Team",
            Self::Settings => "Settings",
        }
    }

    /// Shortcut shown in the tooltip.
    pub fn shortcut(self) -> &'static str {
        match self {
            Self::Dashboard => "⌘1",
            Self::Projects => "⌘2",
            Self::Workspaces => "⌘3",
            Self::Settings => "⌘,",
        }
    }
}

/// What the content area shows: one kept view each (the shell's map of views has these as its
/// keys). What is open inside Projects, Repository, Workspaces and Settings is in the [`Place`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Section {
    /// A project's issues, chats, reviews or team; which one is [`Place::part`].
    #[default]
    Projects,
    /// A repository of a project; which view is [`Place::repo_tab`].
    Repository,
    /// The first page of the Dashboard.
    Overview,
    Sessions,
    Savings,
    Rules,
    Cache,
    Folders,
    Replay,
    Prompts,
    /// A workspace; which one is [`Place::workspace`], and what of it [`Place::workspace_part`].
    Workspaces,
    /// The pages of Settings; which one is in [`Place::settings`].
    Settings,
}

impl Section {
    /// Every section.
    pub const ALL: [Section; 12] = [
        Self::Projects,
        Self::Repository,
        Self::Overview,
        Self::Sessions,
        Self::Savings,
        Self::Rules,
        Self::Cache,
        Self::Folders,
        Self::Replay,
        Self::Prompts,
        Self::Workspaces,
        Self::Settings,
    ];

    /// The pages of the Dashboard icon as the sidebar lists them: the first one alone, the others
    /// under a quiet name.
    pub const GROUPS: [(&'static str, &'static [Section]); 4] = [
        ("", &[Self::Overview]),
        ("Activity", &[Self::Sessions, Self::Prompts]),
        ("Savings", &[Self::Savings, Self::Rules, Self::Replay, Self::Cache]),
        ("Graph", &[Self::Folders]),
    ];

    /// The icon this section belongs to.
    pub fn rail(self) -> Rail {
        match self {
            Self::Projects | Self::Repository => Rail::Projects,
            Self::Workspaces => Rail::Workspaces,
            Self::Settings => Rail::Settings,
            // Named one by one: a section that is added must say where it belongs.
            Self::Overview
            | Self::Sessions
            | Self::Savings
            | Self::Rules
            | Self::Cache
            | Self::Folders
            | Self::Replay
            | Self::Prompts => Rail::Dashboard,
        }
    }

    /// Stable key for prefs.
    pub fn key(self) -> &'static str {
        match self {
            Self::Projects => "projects",
            Self::Repository => "repository",
            Self::Overview => "overview",
            Self::Sessions => "sessions",
            Self::Savings => "savings",
            Self::Rules => "rules",
            Self::Cache => "cache",
            Self::Folders => "folders",
            Self::Replay => "replay",
            Self::Prompts => "prompts",
            Self::Workspaces => "workspaces",
            Self::Settings => "settings",
        }
    }

    /// Parses [`Section::key`].
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|s| s.key() == key)
    }

    /// Name in lists and in the header.
    pub fn label(self) -> &'static str {
        match self {
            Self::Projects => "Projects",
            Self::Repository => "Repository",
            Self::Overview => "Dashboard",
            Self::Sessions => "Sessions",
            Self::Savings => "Savings",
            Self::Rules => "Rules",
            Self::Cache => "Cache",
            Self::Folders => "Folders",
            Self::Replay => "Replay",
            Self::Prompts => "Prompts",
            Self::Workspaces => "Team",
            Self::Settings => "Settings",
        }
    }
}

/// What of a project is shown under the Projects icon, beside the views of its repositories.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ProjectPart {
    /// The board, or the issue that is open on it.
    #[default]
    Board,
    /// Chats, sessions and what is live: which of them is [`Place::conversations`].
    Conversations,
    /// The Reviewer's reviews.
    Reviews,
    /// The workspace it is shared in, and the ways to one.
    Team,
}

impl ProjectPart {
    /// Every part, in the order of the tabs; the views of the repository stand before Team.
    pub const ALL: [ProjectPart; 4] = [Self::Board, Self::Conversations, Self::Reviews, Self::Team];

    /// Stable key for prefs.
    pub fn key(self) -> &'static str {
        match self {
            Self::Board => "board",
            Self::Conversations => "conversations",
            Self::Reviews => "reviews",
            Self::Team => "team",
        }
    }

    /// Parses [`ProjectPart::key`].
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == key)
    }

    /// Name of the tab.
    pub fn label(self) -> &'static str {
        match self {
            Self::Board => "Issues",
            Self::Conversations => "Chats",
            Self::Reviews => "Reviews",
            Self::Team => "Team",
        }
    }
}

/// What of a workspace is shown under the Workspaces icon.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum WorkspacePart {
    /// The channel, what the agents want to post to it, and the message box.
    #[default]
    Chat,
    /// The branches the members share, and the files two of them change at once.
    Branches,
    /// The code the members work on together.
    Repositories,
    /// The members, their computers and what runs there.
    People,
}

impl WorkspacePart {
    /// Every part, in the order of the sidebar.
    pub const ALL: [WorkspacePart; 4] = [Self::Chat, Self::Branches, Self::Repositories, Self::People];

    /// Stable key for prefs.
    pub fn key(self) -> &'static str {
        match self {
            Self::Chat => "chat",
            Self::Branches => "branches",
            Self::Repositories => "repositories",
            Self::People => "people",
        }
    }

    /// Parses [`WorkspacePart::key`].
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.key() == key)
    }

    /// Name of the row.
    pub fn label(self) -> &'static str {
        match self {
            Self::Chat => "Chat",
            Self::Branches => "Branches",
            Self::Repositories => "Repositories",
            Self::People => "People",
        }
    }
}

/// The kinds of conversation with Codex, as the control over their list names them.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ConvKind {
    /// The chats Argus holds with Codex itself. The first question about them starts Codex.
    #[default]
    Chats,
    /// Every Codex session of the project, as a transcript.
    Sessions,
    /// The sessions that run, wait or just finished.
    Live,
}

impl ConvKind {
    /// Every kind, in the order of the control.
    pub const ALL: [ConvKind; 3] = [Self::Chats, Self::Sessions, Self::Live];

    /// Stable key for prefs.
    pub fn key(self) -> &'static str {
        match self {
            Self::Chats => "chats",
            Self::Sessions => "sessions",
            Self::Live => "live",
        }
    }

    /// Parses [`ConvKind::key`].
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|k| k.key() == key)
    }

    /// Name in the control.
    pub fn label(self) -> &'static str {
        match self {
            Self::Chats => "Chats",
            Self::Sessions => "Sessions",
            Self::Live => "Live",
        }
    }
}

/// The pages of Settings, a place of the main window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum SettingsPage {
    #[default]
    Providers,
    /// The skills on this computer, and which of them a model is told of.
    Skills,
    /// The columns of the chosen project's board.
    Board,
    /// The link to the teammates' computers: its switch, its address, its port, who this is.
    Team,
    Proxy,
    Codex,
    Review,
    Tokens,
    Appearance,
    Updates,
}

impl SettingsPage {
    /// Every page, in order.
    pub const ALL: [SettingsPage; 10] = [
        Self::Providers,
        Self::Skills,
        Self::Board,
        Self::Team,
        Self::Proxy,
        Self::Codex,
        Self::Review,
        Self::Tokens,
        Self::Appearance,
        Self::Updates,
    ];

    /// The pages as the sidebar lists them: under a quiet name, Updates last.
    pub const GROUPS: [(&'static str, &'static [SettingsPage]); 4] = [
        ("AI", &[Self::Providers, Self::Skills, Self::Review]),
        ("Projects", &[Self::Board, Self::Team]),
        ("Engine", &[Self::Proxy, Self::Codex, Self::Tokens]),
        ("App", &[Self::Appearance, Self::Updates]),
    ];

    /// Name of the page.
    pub fn label(self) -> &'static str {
        match self {
            Self::Providers => "AI providers",
            Self::Skills => "Skills",
            Self::Board => "Board",
            Self::Team => "Team link",
            Self::Proxy => "Proxy",
            Self::Codex => "Codex",
            Self::Review => "Code review",
            Self::Tokens => "Tokens",
            Self::Appearance => "Appearance",
            Self::Updates => "Updates",
        }
    }
}

/// A worktree of a member, as the page People lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorktreeOf {
    /// The fingerprint of the member.
    pub member: String,
    /// The repository of the workspace, by its id.
    pub repo: String,
    /// The name of its folder.
    pub name: String,
}

/// Where something belongs: the open project, and the repository in its folder. Neither: nobody
/// says whose it is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Home {
    pub project: Option<SharedString>,
    pub repository: Option<SharedString>,
}

/// Where the user is: the section and what is open in each of them. Back and forward move
/// between these. One struct of plain values, so that two places can be compared and a place can
/// be kept in the history; nothing of the window is in it.
#[derive(Debug, Clone, PartialEq)]
pub struct Place {
    pub section: Section,
    /// The page last shown under the Dashboard icon.
    pub page: Section,
    /// What was last shown under the Projects icon: a part of a project, or a view of a
    /// repository.
    pub work: Section,
    /// The project that is looked at; `None` = all projects.
    pub project: Option<SharedString>,
    /// The repository in the project's folder that it is narrowed to, by its project id. It goes
    /// when another project is chosen. Not saved.
    pub repository: Option<SharedString>,
    /// What of it Projects shows.
    pub part: ProjectPart,
    /// The issue that is open on the board.
    pub issue: Option<SharedString>,
    /// Which conversations are listed.
    pub conversations: ConvKind,
    /// The chat that is read; `None` = the page that starts one.
    pub chat: Option<SharedString>,
    /// The session that is read.
    pub session: Option<SharedString>,
    /// The live session that is read, and which of them are listed.
    pub live: Option<SharedString>,
    pub live_filter: LiveFilter,
    /// The review that is read; `None` = the page that starts one.
    pub review: Option<SharedString>,
    /// The view of Repository.
    pub repo_tab: RepoTab,
    /// The service that all of this is narrowed to, of the chosen repository or of the project: its path
    /// (`projects[].services[].path`, what an issue and a session hold). It goes when another
    /// project is chosen. Set by [`AppState::set_service`].
    pub service: Option<String>,
    /// The workspace of Workspaces, by its id. `None`, or one that is not listed any more: the one
    /// the engine lists before the others, which is then written here
    /// ([`AppState::settle_workspace`]).
    pub workspace: Option<String>,
    /// What of it is shown.
    pub workspace_part: WorkspacePart,
    /// The branch whose page is open under Branches, by its id; `None`: the list of them. Not
    /// saved.
    pub workspace_branch: Option<String>,
    /// Whose changes the page of the branch shows, as [`Of::key`] names it; empty: the branch
    /// itself.
    pub workspace_of: String,
    /// The worktree of a member whose changes are open under People; `None`: the members. Not
    /// saved.
    pub workspace_worktree: Option<WorktreeOf>,
    /// The page that says what a workspace is, with the ways to one, although this computer has
    /// workspaces: a project that has none leads here. Not saved.
    pub workspace_start: bool,
    /// The page of Settings last shown.
    pub settings: SettingsPage,
}

impl Default for Place {
    /// The board of all projects. `page` is the Dashboard's first page, not the first section.
    fn default() -> Self {
        Self {
            section: Section::Projects,
            page: Section::Overview,
            work: Section::Projects,
            project: None,
            repository: None,
            part: ProjectPart::default(),
            issue: None,
            conversations: ConvKind::default(),
            chat: None,
            session: None,
            live: None,
            live_filter: LiveFilter::default(),
            review: None,
            repo_tab: RepoTab::default(),
            service: None,
            workspace: None,
            workspace_part: WorkspacePart::default(),
            workspace_branch: None,
            workspace_of: String::new(),
            workspace_worktree: None,
            workspace_start: false,
            settings: SettingsPage::default(),
        }
    }
}

impl Place {
    /// Settings on the page that is asked for, else on the page shown there last (the first one
    /// at the start).
    pub fn show_settings(&mut self, page: Option<SettingsPage>) {
        self.section = Section::Settings;
        self.settings = page.unwrap_or(self.settings);
    }

    /// The page of Settings, while Settings is the place.
    pub fn settings_page(&self) -> Option<SettingsPage> {
        (self.section == Section::Settings).then_some(self.settings)
    }

    /// A part of the project, under the Projects icon.
    pub fn show_part(&mut self, part: ProjectPart) {
        self.section = Section::Projects;
        self.part = part;
    }

    /// A part of the project as its tab opens it: the board is the board itself, not the issue
    /// that was open on it.
    pub fn show_part_from_tab(&mut self, part: ProjectPart) {
        self.show_part(part);
        if part == ProjectPart::Board {
            self.issue = None;
        }
    }

    /// The conversations of a kind.
    pub fn show_conversations(&mut self, kind: ConvKind) {
        self.show_part(ProjectPart::Conversations);
        self.conversations = kind;
    }

    /// A view of the repository.
    pub fn show_repo(&mut self, tab: RepoTab) {
        self.section = Section::Repository;
        self.repo_tab = tab;
    }

    /// A part of the workspace that is chosen. Branches is the list of them, not the one that was
    /// open, and People are the members.
    pub fn show_workspace_part(&mut self, part: WorkspacePart) {
        // The tab of a project shows the parts of its workspace itself.
        if !self.is_team() {
            self.section = Section::Workspaces;
        }
        self.workspace_part = part;
        (self.workspace_branch, self.workspace_of) = (None, String::new());
        self.workspace_worktree = None;
        self.workspace_start = false;
    }

    /// Another workspace, on the part that was shown last.
    pub fn choose_workspace(&mut self, workspace: impl Into<String>) {
        self.show_workspace_part(self.workspace_part);
        self.workspace = Some(workspace.into());
    }

    /// The page of a branch, with the changes of somebody or, together, what everybody sent.
    pub fn show_branch(&mut self, workspace: &str, branch: &str, of: &Of) {
        self.show_workspace_part(WorkspacePart::Branches);
        self.workspace = Some(workspace.into());
        self.workspace_branch = Some(branch.into());
        self.workspace_of = match of {
            Of::Together => String::new(),
            of => of.key(),
        };
    }

    /// The branch whose page is the place.
    pub fn open_branch(&self) -> Option<&str> {
        self.workspace_shown().filter(|part| *part == WorkspacePart::Branches)?;
        self.workspace_branch.as_deref()
    }

    /// The changes in a worktree of a member.
    pub fn show_worktree(&mut self, workspace: &str, worktree: WorktreeOf) {
        self.show_workspace_part(WorkspacePart::People);
        self.workspace = Some(workspace.into());
        self.workspace_worktree = Some(worktree);
    }

    /// The worktree whose changes are the place.
    pub fn open_worktree(&self) -> Option<&WorktreeOf> {
        self.workspace_shown().filter(|part| *part == WorkspacePart::People)?;
        self.workspace_worktree.as_ref()
    }

    /// The page that says what a workspace is and leads to one.
    /// The page Team of the rail, with the workspace that was shown last: also from the tab Team
    /// of a project, which shows the one of that project.
    fn show_team(&mut self) {
        self.section = Section::Workspaces;
        self.show_workspace_part(self.workspace_part);
    }

    pub fn show_workspace_start(&mut self) {
        self.section = Section::Workspaces;
        self.workspace_start = true;
    }

    /// Another project, or all of them. What was open belonged to the one that is left. The
    /// workspace stays: it is shared by people, and not a part of the project.
    pub fn choose_project(&mut self, project: Option<SharedString>) {
        if self.project == project {
            return;
        }
        self.project = project;
        self.issue = None;
        self.chat = None;
        self.session = None;
        self.live = None;
        self.review = None;
        self.repository = None;
        self.service = None;
    }

    /// A project, a repository in it, a service of either: what a row of the sidebar chooses. The
    /// page of an issue gives way to the issues, as many as the row says.
    pub fn choose(&mut self, project: Option<SharedString>, repository: Option<SharedString>, service: Option<String>) {
        self.choose_project(project);
        self.issue = None;
        // What is read was listed for the part that is left.
        if self.repository != repository {
            (self.chat, self.session, self.live, self.review) = (None, None, None, None);
        }
        self.repository = repository;
        self.service = service.filter(|path| !path.is_empty());
        if self.project.is_none() && self.section == Section::Repository {
            // All projects together have no repository.
            self.show_part(ProjectPart::Board);
        }
        if self.project.is_none() && self.part == ProjectPart::Team {
            self.part = ProjectPart::Board;
        }
    }

    /// Makes room for something that is opened next and belongs to `home`. All projects hold
    /// everything; a chosen project that is another one gives way to it, and so does a repository
    /// in it that is another one.
    pub fn hold(&mut self, home: &Home) {
        if self.project.is_some() && self.project != home.project {
            self.choose_project(home.project.clone());
        }
        if self.repository.is_some() && self.repository != home.repository {
            (self.repository, self.service) = (None, None);
        }
    }

    /// `known` says which folders are open. A place that names a repository in one of them as
    /// its project, as other parts of the app and older preferences do, is the project with that
    /// repository chosen. A repository or a service that is there no more is not chosen any more:
    /// no row of the sidebar would say what is left out.
    fn settle(&mut self, known: Known) {
        let Some(id) = self.project.clone() else { return };
        if let Some(holder) = known.holder(&id).filter(|holder| *holder.id != *id) {
            (self.project, self.repository) = (Some(holder.id.clone().into()), Some(id));
        }
        let Some(project) = self.project.as_deref().and_then(|id| known.get(id)) else {
            return;
        };
        let has = |one: &SharedString| project.holds.iter().any(|held| *held == **one);
        if !self.repository.as_ref().is_none_or(has) {
            (self.repository, self.service) = (None, None);
        }
        let of = self
            .repository
            .as_deref()
            .and_then(|id| known.get(id))
            .unwrap_or(project);
        let has = |path: &String| of.services.iter().any(|service| service.path == *path);
        if !self.service.as_ref().is_none_or(has) {
            self.service = None;
        }
    }

    /// The board, or an issue of it, is the place.
    pub fn is_board(&self) -> bool {
        self.section == Section::Projects && self.part == ProjectPart::Board
    }

    /// The issue whose page is the place.
    pub fn open_issue(&self) -> Option<&SharedString> {
        self.issue.as_ref().filter(|_| self.is_board())
    }

    /// The issue `issue` is in the project `to` now and no longer in `from`. A place that shows
    /// it goes with it: whether this one does.
    fn follow(&mut self, issue: &str, from: &str, to: &SharedString) -> bool {
        let shows = self.issue.as_deref() == Some(issue) && self.project.as_deref() == Some(from);
        if shows {
            (self.project, self.repository, self.service) = (Some(to.clone()), None, None);
        }
        shows
    }

    /// The reviews are the place.
    pub fn is_reviews(&self) -> bool {
        self.section == Section::Projects && self.part == ProjectPart::Reviews
    }

    /// The team of the project is the place.
    pub fn is_team(&self) -> bool {
        self.section == Section::Projects && self.part == ProjectPart::Team
    }

    /// The project's own head stands over the page, with its name and its tabs. The page of an
    /// issue has all of the height: it says itself where it belongs.
    pub fn has_project_head(&self) -> bool {
        self.section.rail() == Rail::Projects && self.open_issue().is_none()
    }

    /// What of a workspace is the place, in Team and in the tab of a project (the page that
    /// says what a workspace is shows none).
    pub fn workspace_shown(&self) -> Option<WorkspacePart> {
        let there = self.section == Section::Workspaces || self.is_team();
        (there && !self.workspace_start).then_some(self.workspace_part)
    }

    /// The kind of conversations that is listed, while conversations are the place.
    pub fn conversation(&self) -> Option<ConvKind> {
        (self.section == Section::Projects && self.part == ProjectPart::Conversations).then_some(self.conversations)
    }

    /// The chats are the place: the list of them, one of them, or the page that starts one.
    pub fn is_chats(&self) -> bool {
        self.conversation() == Some(ConvKind::Chats)
    }

    /// The sessions are the place.
    pub fn is_sessions(&self) -> bool {
        self.conversation() == Some(ConvKind::Sessions)
    }

    /// What is live is the place.
    pub fn is_live(&self) -> bool {
        self.conversation() == Some(ConvKind::Live)
    }

    /// The view of the repository, while Repository is the place.
    pub fn repo(&self) -> Option<RepoTab> {
        (self.section == Section::Repository).then_some(self.repo_tab)
    }

    /// The name of the place, for "Back to …": the part of the project, the view of the
    /// repository, the page of the Dashboard; in Settings and in Workspaces the icon too, since
    /// some of their pages have the name of another icon's page.
    pub fn label(&self) -> String {
        match self.section {
            Section::Settings => format!("{} > {}", self.section.label(), self.settings.label()),
            Section::Workspaces => match self.workspace_shown() {
                Some(part) => format!("{} > {}", self.section.label(), part.label()),
                None => self.section.label().to_string(),
            },
            Section::Repository => self.repo_tab.label().to_string(),
            Section::Projects => match self.conversation() {
                Some(kind) => kind.label().to_string(),
                None => self.part.label().to_string(),
            },
            page => page.label().to_string(),
        }
    }

    /// Names what the content shows, for its fade ([`theme::enter`]): another name for another
    /// kind of page or another project, the same one while only what is read changes. Made of
    /// the place alone, never of what a poll brings.
    pub fn enter_key(&self) -> String {
        let project = self.project.as_deref().unwrap_or("all");
        let open = |is: bool| if is { "open" } else { "list" };
        match self.section {
            Section::Settings => format!("enter-settings-{:?}", self.settings),
            Section::Repository => {
                let repository = self.repository.as_deref().unwrap_or("first");
                format!("enter-repository-{}-{project}-{repository}", self.repo_tab.key())
            }
            // Another workspace is another page. While none is chosen yet there is nothing of one
            // to see: it fades in when the engine has named it.
            Section::Workspaces => match (self.workspace_shown(), self.workspace.as_deref()) {
                (Some(part), workspace) => {
                    let open = match self.open_branch().is_some() || self.open_worktree().is_some() {
                        true => "-open",
                        false => "",
                    };
                    format!(
                        "enter-workspaces-{}{open}-{}",
                        part.key(),
                        workspace.unwrap_or("listed")
                    )
                }
                (None, _) => "enter-workspaces-start".to_string(),
            },
            Section::Projects => {
                let (part, open) = match self.conversation() {
                    Some(ConvKind::Chats) => ("chats", open(self.chat.is_some())),
                    Some(ConvKind::Sessions) => ("sessions", open(self.session.is_some())),
                    Some(ConvKind::Live) => ("live", "open"),
                    None if self.part == ProjectPart::Reviews => ("reviews", open(self.review.is_some())),
                    None if self.part == ProjectPart::Team => ("team", self.workspace_part.key()),
                    None => ("board", open(self.issue.is_some())),
                };
                format!("enter-{part}-{open}-{project}")
            }
            page => format!("enter-{}", page.key()),
        }
    }

    /// The page has a list column, shown or not: the conversations of a kind, or the reviews. The
    /// board, an open issue, the repository, the Dashboard, a workspace and Settings have none.
    fn has_list(&self) -> bool {
        self.is_reviews() || self.conversation().is_some()
    }

    /// The list column has the control that picks the kind of conversation over it.
    pub fn has_kinds(&self) -> bool {
        self.conversation().is_some()
    }

    /// Something of the list is open beside it: a chat, a session, a live session, a review. The
    /// pages that start a chat or a review, and "pick one", are not; nor is the live session that
    /// is shown before one was picked, or the list would leave as soon as it came.
    fn has_open(&self) -> bool {
        match self.conversation() {
            Some(ConvKind::Chats) => self.chat.is_some(),
            Some(ConvKind::Sessions) => self.session.is_some(),
            Some(ConvKind::Live) => self.live.is_some(),
            None => self.is_reviews() && self.review.is_some(),
        }
    }

    /// The place the saved preferences name: where the app opens. A file of 0.5.5 names sections
    /// that are parts of Projects now ("board", "chat", "live", "reviews"), and kept a project
    /// for its board apart from the one of its sessions. A file of 0.8.0 names the team of a
    /// project as a part of it; that is Workspaces now. Settings is never saved, and a file that
    /// names it, or a key this version does not know, opens the first place.
    pub fn saved(prefs: &Prefs) -> Self {
        let key = |text: &Option<String>| text.clone().filter(|id| !id.is_empty()).map(SharedString::from);
        let part = prefs.part.as_deref().and_then(ProjectPart::from_key);
        let mut place = Self {
            project: key(&prefs.project),
            part: part.unwrap_or_default(),
            repo_tab: prefs
                .project_tab
                .as_deref()
                .and_then(RepoTab::from_key)
                .unwrap_or_default(),
            // Until Chats was opened once, Conversations begins with the sessions: the first
            // question about chats starts Codex.
            conversations: match prefs.conversations.as_deref().and_then(ConvKind::from_key) {
                Some(kind) => kind,
                None if prefs.chats => ConvKind::Chats,
                None => ConvKind::Sessions,
            },
            workspace: prefs.workspace.clone().filter(|id| !id.is_empty()),
            workspace_part: prefs
                .workspace_part
                .as_deref()
                .and_then(WorkspacePart::from_key)
                .unwrap_or_default(),
            ..Self::default()
        };
        if place.project.is_none() && place.part == ProjectPart::Team {
            place.part = ProjectPart::Board;
        }
        match prefs.section.as_deref() {
            // 0.5.5: each of these had every project in its list at the start.
            Some("board") => {
                place.show_part(ProjectPart::Board);
                place.project = key(&prefs.board);
            }
            Some("chat") => {
                place.show_conversations(ConvKind::Chats);
                place.project = None;
            }
            Some("live") => {
                place.show_conversations(ConvKind::Live);
                place.project = None;
            }
            Some("reviews") => {
                place.show_part(ProjectPart::Reviews);
                place.project = None;
            }
            // 0.5.5: a project with its views, or the sessions of every project.
            Some("projects") if part.is_none() => match place.project {
                Some(_) => place.section = Section::Repository,
                None => place.show_conversations(ConvKind::Sessions),
            },
            Some(key) => match Section::from_key(key) {
                Some(Section::Settings) | None => {}
                Some(section) => {
                    place.section = section;
                    match section.rail() {
                        Rail::Dashboard => place.page = section,
                        Rail::Projects => place.work = section,
                        _ => {}
                    }
                }
            },
            None => {}
        }
        place
    }

    /// Writes the place into the preferences. An older app finds the project under both of its
    /// names.
    fn keep(&self, prefs: &mut Prefs) {
        // Settings is not where the work is: the app opens where the user was before it.
        if self.section != Section::Settings {
            prefs.section = Some(self.section.key().to_string());
        }
        prefs.part = Some(self.part.key().to_string());
        prefs.conversations = Some(self.conversations.key().to_string());
        prefs.project = self.project.as_ref().map(|p| p.to_string());
        prefs.board = prefs.project.clone();
        prefs.project_tab = Some(self.repo_tab.key().to_string());
        prefs.workspace = self.workspace.clone();
        prefs.workspace_part = Some(self.workspace_part.key().to_string());
        prefs.chats |= self.is_chats();
    }
}

/// Whether the list column of a page is shown, and what ⌘\ does to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ListColumn {
    /// The page has one.
    has: bool,
    /// The user hid it (saved).
    hidden: bool,
    /// The window is narrow and something is open beside the list: the list gives way.
    gives_way: bool,
    /// The user asked for it all the same (until the app quits).
    kept: bool,
}

impl ListColumn {
    fn shown(self) -> bool {
        self.has && !self.hidden && (!self.gives_way || self.kept)
    }

    /// After ⌘\: (hidden, kept). On a page with a list one press always changes what is seen;
    /// on a page without one it changes nothing, so that no list is hidden unseen.
    fn toggled(self) -> (bool, bool) {
        if !self.has {
            return (self.hidden, self.kept);
        }
        match (self.gives_way, self.shown()) {
            (false, _) => (!self.hidden, self.kept),
            (true, true) => (false, false),
            (true, false) => (false, true),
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

/// The views of a repository of a project, each a tab beside the project's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RepoTab {
    /// What changed in a worktree, file by file. Called "Review" before the Reviewer had
    /// reviews of its own; the saved key stays `review`.
    #[default]
    Changes,
    Branches,
    Worktrees,
    /// The databases its files describe.
    Tables,
    /// Its recorded profiles.
    Flame,
}

impl RepoTab {
    /// Every view, in order.
    pub const ALL: [RepoTab; 5] = [
        Self::Changes,
        Self::Branches,
        Self::Worktrees,
        Self::Tables,
        Self::Flame,
    ];

    /// Its scroll bar stands in the page's margin, so the view keeps the margin itself.
    pub fn is_wide(self) -> bool {
        matches!(self, Self::Tables | Self::Flame)
    }

    /// Stable key for prefs: the keys `project_tab` had in 0.5.5.
    pub fn key(self) -> &'static str {
        match self {
            Self::Worktrees => "worktrees",
            Self::Branches => "branches",
            Self::Changes => "review",
            Self::Tables => "tables",
            Self::Flame => "flame",
        }
    }

    /// Parses [`RepoTab::key`].
    pub fn from_key(key: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.key() == key)
    }

    /// Name of the tab.
    pub fn label(self) -> &'static str {
        match self {
            Self::Worktrees => "Worktrees",
            Self::Branches => "Branches",
            Self::Changes => "Changes",
            Self::Tables => "Database",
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
    /// Another number for each message of this run of the app: what names its card.
    pub serial: u64,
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
    /// [`Section::key`] of the place. 0.5.5 also wrote `chat`, `live`, `board` and `reviews`
    /// here, which are parts of Projects now ([`Place::saved`]).
    pub section: Option<String>,
    /// [`ProjectPart::key`]: what of the project was shown last. 0.5.5 wrote none.
    pub part: Option<String>,
    /// [`ConvKind::key`]: the conversations listed last. 0.5.5 wrote none.
    pub conversations: Option<String>,
    /// The project of Projects and Repository; none = all projects.
    pub project: Option<String>,
    /// [`RepoTab::key`], under the name it had when the views were tabs of the project.
    pub project_tab: Option<String>,
    /// 0.5.5 kept the project of its board here. Written with the same project, for an older
    /// app that reads the file.
    pub board: Option<String>,
    /// The id of the workspace shown last.
    pub workspace: Option<String>,
    /// [`WorkspacePart::key`]: what of it was shown last.
    pub workspace_part: Option<String>,
    /// Chats were opened before: the menu bar and the rail say when one waits. Until then nobody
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
    /// Groups of the sidebar by name -> folded. A group that is not named here is as it is at
    /// first: open, but for the deleted folders. A file from before 0.7.0 names none; something
    /// else than groups under this key reads as none and leaves the rest of the file as it is.
    #[serde(deserialize_with = "crate::api::models::lenient")]
    pub sidebar_folded: BTreeMap<String, bool>,
    /// The id of a workspace -> the number of the newest post of its channel that was read here.
    /// One that is not named was never opened: nothing of it counts as new.
    #[serde(deserialize_with = "crate::api::models::lenient")]
    pub team_seen: BTreeMap<String, i64>,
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

/// What a review is to be started on: handed to the page that starts one by the row "Review" of
/// an issue. The page takes it once and chooses the project and the pull request or worktree.
#[derive(Debug, Clone, PartialEq)]
pub struct ReviewOf {
    /// Another number for each wish, so that the page takes one once.
    pub serial: u64,
    pub project: SharedString,
    /// The open pull request of the issue's branch.
    pub pull_request: Option<i64>,
    /// Else the issue's worktree: its path.
    pub worktree: Option<String>,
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
    /// The open project and the repository that its pages of git stay with while none is chosen.
    stays: Option<(String, String)>,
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
    /// The main window is narrower than [`theme::LIST_GIVES_WAY`].
    narrow: bool,
    /// The list column is shown in a narrow window although something is open beside it.
    list_kept: bool,
    /// How often the user, or a change, asked for everything anew.
    pub refreshes: u32,
    /// The worktree that Review was opened for and does not show yet: its project and its path.
    review_worktree: Option<(SharedString, String)>,
    /// The work a review was asked for from an issue's page (see [`ReviewOf`]).
    pub review_of: Option<ReviewOf>,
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

        let place = Place::saved(&prefs);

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
            stays: None,
            projects_error: None,
            projects_supported: None,
            place,
            back: Vec::new(),
            forward: Vec::new(),
            prefs,
            prefs_path,
            main_window_visible: false,
            narrow: false,
            list_kept: false,
            refreshes: 0,
            review_worktree: None,
            review_of: None,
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

    /// Every project the engine lists, asked how they belong together.
    pub fn known(&self) -> Known<'_> {
        Known(self.projects.as_ref().map_or(&[], |all| &all.projects))
    }

    /// Where the user can work: the open projects and what lies in them, the one that was worked
    /// in last first; a folder that is gone comes after every one that is there.
    pub fn projects_sorted(&self) -> Vec<&Project> {
        let mut list = self.known().listed();
        // One that nobody opened can be worked in while it is shown.
        let guest = self.current_project();
        let guest = guest.filter(|guest| !list.iter().any(|one| one.id == guest.id));
        list.extend(guest);
        sort_projects(&mut list);
        list
    }

    /// The projects the user opened, by their names.
    pub fn open_projects(&self) -> Vec<&Project> {
        self.known().open()
    }

    /// The project with this id.
    pub fn project(&self, id: &str) -> Option<&Project> {
        self.known().get(id)
    }

    /// The open project something belongs to, and the repository in it.
    pub fn home_of(&self, id: Option<&str>) -> Home {
        let Some(id) = id else { return Home::default() };
        let own = || SharedString::from(id.to_string());
        // Two open projects can lie in each other. The one that is shown stays when it has it.
        let has = |one: &&Project| one.is_open() && one.holds.iter().any(|held| held == id);
        let holder = self.current_project().filter(has).or_else(|| self.known().holder(id));
        match holder.filter(|holder| holder.id != id) {
            Some(holder) => Home {
                project: Some(holder.id.clone().into()),
                repository: Some(own()),
            },
            None => Home {
                project: Some(own()),
                repository: None,
            },
        }
    }

    /// The project whose issues, chats and reviews are shown; none shows those of all. One that
    /// was chosen the last time and is gone since counts as none.
    pub fn chosen_project(&self) -> Option<&SharedString> {
        let open = self.place.project.as_ref()?;
        (self.projects.is_none() || self.project(open).is_some()).then_some(open)
    }

    /// [`AppState::chosen_project`], under the name it had while the board had a project of its
    /// own.
    pub fn board_project(&self) -> Option<&SharedString> {
        self.chosen_project()
    }

    /// The selected project, if it is still listed.
    pub fn current_project(&self) -> Option<&Project> {
        self.project(self.place.project.as_ref()?)
    }

    /// The repository of it that is chosen in the sidebar.
    pub fn chosen_repository(&self) -> Option<&Project> {
        let (project, chosen) = (self.current_project()?, self.place.repository.as_ref()?);
        let held = project.holds.iter().any(|id| *id == **chosen);
        held.then(|| self.project(chosen)).flatten()
    }

    /// The repository whose changes, branches, worktrees, tables and flame graphs are shown: the
    /// chosen one, else the one the pages stay with ([`AppState::stay_with_repository`]).
    pub fn current_repository(&self) -> Option<&Project> {
        let project = self.current_project()?;
        let stays = self.stays.as_ref().filter(|(of, _)| *of == project.id);
        let chosen = self.place.repository.as_deref();
        let chosen = chosen.or_else(|| stays.map(|(_, repository)| repository.as_str()));
        Some(self.known().repository(project, chosen))
    }

    /// While no repository of the open project is chosen, the pages of git stay with the one that
    /// was worked in last when the project was opened: work that goes on in another one meanwhile
    /// does not change the page under the reader.
    fn stay_with_repository(&mut self) {
        let Some(project) = self.current_project() else {
            self.stays = None;
            return;
        };
        let is_there = |id: &String| project.holds.contains(id);
        if !matches!(&self.stays, Some((of, repository)) if *of == project.id && is_there(repository)) {
            let repository = self.known().repository(project, None);
            self.stays = Some((project.id.clone(), repository.id.clone()));
        }
    }

    /// The project that the engine is asked about for the page that is shown: the repository on
    /// the pages of git; else what the sidebar has chosen, whose sessions are listed.
    pub fn asked_project(&self) -> Option<&Project> {
        match self.place.section {
            Section::Repository => self.current_repository(),
            _ => self.scoped_project(),
        }
    }

    /// What the sidebar has chosen: the repository, else the project.
    pub fn scoped_project(&self) -> Option<&Project> {
        self.chosen_repository().or_else(|| self.current_project())
    }

    /// The projects of the Dashboard and of the menu-bar panel: the open ones and, while somebody
    /// works there, any other folder. The one that was worked in last comes first.
    pub fn projects_at_hand(&self) -> Vec<&Project> {
        let known = self.known();
        let busy = |one: &&Project| one.running + one.waiting > 0 && known.holder(&one.id).is_none();
        let mut all = known.open();
        all.extend(known.0.iter().filter(busy));
        all.sort_by_key(|project| std::cmp::Reverse(project.last_activity));
        all
    }

    /// What is looked at, for everything that lists.
    pub fn scope(&self) -> Scope {
        let project = self.chosen_project().map(|id| &**id);
        let (repository, service) = (self.place.repository.as_deref(), self.place.service.as_deref());
        self.known().scope(project, repository, service)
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

    /// Shows a message on the card under the page. The rule of every notice holds
    /// (`ui/overlay.rs`): what went well or only tells something goes by itself after
    /// [`NOTICE_STAYS`]; a failure and a warning stay until they are closed.
    pub fn say(&mut self, text: impl Into<SharedString>, tone: Tone, cx: &mut Context<Self>) {
        use std::sync::atomic::{AtomicU64, Ordering};
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let message = Message {
            text: text.into(),
            tone,
            at: Instant::now(),
            serial: SERIAL.fetch_add(1, Ordering::Relaxed),
        };
        self.message = Some(message.clone());
        self._message_timer = goes_by_itself(tone).then(|| {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(NOTICE_STAYS).await;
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
        let known = Known(self.projects.as_ref().map_or(&[], |all| &all.projects));
        let change = |place: &mut Place| {
            change(place);
            place.settle(known);
        };
        if step(&mut self.place, &mut self.back, &mut self.forward, change) {
            self.arrived(cx);
        }
    }

    /// Where [`AppState::go_back`] leads.
    pub fn back_to(&self) -> Option<&Place> {
        self.back.last()
    }

    /// Where [`AppState::go_forward`] leads; there is such a place after going back.
    pub fn forward_to(&self) -> Option<&Place> {
        self.forward.last()
    }

    /// The open issue is in the project `to` now and no longer in `from`: what is shown is that
    /// project. No step to go back from, as the user went nowhere.
    pub fn issue_went(&mut self, issue: &str, from: &str, to: &SharedString, cx: &mut Context<Self>) {
        for place in self.back.iter_mut().chain(&mut self.forward) {
            place.follow(issue, from, to);
        }
        if self.place.follow(issue, from, to) {
            self.arrived(cx);
        }
        let _ = self.projects_kick.unbounded_send(());
    }

    /// The place before this one.
    pub fn go_back(&mut self, cx: &mut Context<Self>) {
        let known = Known(self.projects.as_ref().map_or(&[], |all| &all.projects));
        if let Some(place) = other_place(&mut self.back, &self.place, known) {
            self.forward.push(std::mem::replace(&mut self.place, place));
        }
        self.arrived(cx);
    }

    /// Undoes [`AppState::go_back`].
    pub fn go_forward(&mut self, cx: &mut Context<Self>) {
        let known = Known(self.projects.as_ref().map_or(&[], |all| &all.projects));
        if let Some(place) = other_place(&mut self.forward, &self.place, known) {
            self.back.push(std::mem::replace(&mut self.place, place));
        }
        self.arrived(cx);
    }

    /// The project `id` was removed: all projects are shown when it was the one that is, and no
    /// step back leads to it.
    pub fn left_project(&mut self, id: &str, cx: &mut Context<Self>) {
        let of_it = |place: &Place| place.project.as_deref() == Some(id);
        if of_it(&self.place) {
            self.choose_project(None, cx);
        }
        for place in self.back.iter_mut().chain(&mut self.forward) {
            if of_it(place) {
                place.choose(None, None, None);
            }
        }
    }

    /// Saves where the user is and lets the views follow.
    fn arrived(&mut self, cx: &mut Context<Self>) {
        self.place
            .settle(Known(self.projects.as_ref().map_or(&[], |all| &all.projects)));
        self.stay_with_repository();
        self.place.keep(&mut self.prefs);
        self.save_prefs(cx);
        cx.notify();
    }

    /// Shows a section: a page of the Dashboard, or what was open last under another icon.
    pub fn select_section(&mut self, section: Section, cx: &mut Context<Self>) {
        self.go(|place| place.section = section, cx);
    }

    /// A click on a place of the rail: what was open under it last. A second click on Projects
    /// leads home, to the issues.
    pub fn select_rail(&mut self, rail: Rail, cx: &mut Context<Self>) {
        self.go(
            |place| {
                place.section = match rail {
                    Rail::Projects if place.section.rail() == Rail::Projects => {
                        return place.show_part_from_tab(ProjectPart::Board);
                    }
                    Rail::Projects => place.work,
                    Rail::Dashboard => place.page,
                    // The workspace that was shown last, not the page a project led to.
                    Rail::Workspaces => return place.show_team(),
                    Rail::Settings => Section::Settings,
                }
            },
            cx,
        );
    }

    /// Shows a part of the chosen project: its board, its conversations, its reviews.
    pub fn select_part(&mut self, part: ProjectPart, cx: &mut Context<Self>) {
        self.go(|place| place.show_part(part), cx);
    }

    /// Lists the conversations of a kind, with what was open among them last.
    pub fn select_conversations(&mut self, kind: ConvKind, cx: &mut Context<Self>) {
        self.go(|place| place.show_conversations(kind), cx);
    }

    /// Shows a part of the workspace that is chosen.
    pub fn select_workspace_part(&mut self, part: WorkspacePart, cx: &mut Context<Self>) {
        self.go(|place| place.show_workspace_part(part), cx);
    }

    /// Chooses a workspace and stays on the part that is shown.
    pub fn choose_workspace(&mut self, workspace: impl Into<String>, cx: &mut Context<Self>) {
        self.go(|place| place.choose_workspace(workspace), cx);
    }

    /// Opens a part of a workspace: for everything that leads to one from elsewhere (the menu-bar
    /// panel, a link in a post, a workspace that was just made).
    pub fn open_workspace(&mut self, workspace: impl Into<String>, part: WorkspacePart, cx: &mut Context<Self>) {
        self.go(
            |place| {
                // It may be another workspace than that of the project whose tab is shown.
                place.section = Section::Workspaces;
                place.show_workspace_part(part);
                place.workspace = Some(workspace.into());
            },
            cx,
        );
    }

    /// Opens the page of a branch of a workspace, with the changes of somebody or, together, what
    /// everybody sent.
    pub fn open_branch(&mut self, workspace: &str, branch: &str, of: Of, cx: &mut Context<Self>) {
        self.go(|place| place.show_branch(workspace, branch, &of), cx);
    }

    /// Opens the changes in a worktree of a member of a workspace.
    pub fn open_worktree(&mut self, workspace: &str, worktree: WorktreeOf, cx: &mut Context<Self>) {
        self.go(|place| place.show_worktree(workspace, worktree), cx);
    }

    /// Opens the page that says what a workspace is, with a project chosen for the one that is
    /// made or joined there.
    pub fn start_workspace(&mut self, cx: &mut Context<Self>) {
        self.go(Place::show_workspace_start, cx);
    }

    /// Writes the workspace that is shown into the place, when the place named none or one that is
    /// gone: from then on it stays the one that is shown, whatever else is listed before it. No
    /// step of the history: the user went nowhere.
    pub fn settle_workspace(&mut self, workspace: &str, cx: &mut Context<Self>) {
        if self.place.workspace_start || self.place.workspace.as_deref() != Some(workspace) {
            self.place.workspace = Some(workspace.to_string());
            self.place.workspace_start = false;
            self.arrived(cx);
        }
    }

    /// The project whose tab Team is shown has no workspace: the page says what one is.
    pub fn settle_no_workspace(&mut self, cx: &mut Context<Self>) {
        if !self.place.workspace_start {
            self.place.workspace_start = true;
            self.arrived(cx);
        }
    }

    /// A workspace was made for the project whose tab is shown: it is shown there. Made anywhere
    /// else, it is opened in Team.
    pub fn made_workspace(&mut self, workspace: impl Into<String>, cx: &mut Context<Self>) {
        let workspace = workspace.into();
        if !self.place.is_team() {
            return self.open_workspace(workspace, WorkspacePart::Chat, cx);
        }
        self.settle_workspace(&workspace, cx);
    }

    /// Chooses a project (`None`: all of them) and stays on the page.
    pub fn choose_project(&mut self, project: Option<SharedString>, cx: &mut Context<Self>) {
        self.choose(project, None, None, cx);
    }

    /// Chooses a project, a repository in it, a service of either, and stays on the page.
    pub fn choose(
        &mut self,
        project: Option<SharedString>,
        repository: Option<SharedString>,
        service: Option<String>,
        cx: &mut Context<Self>,
    ) {
        for id in project.iter().chain(&repository) {
            self.mark_seen_quiet(id);
        }
        self.go(|place| place.choose(project, repository, service), cx);
        let _ = self.projects_kick.unbounded_send(());
    }

    /// Narrows the board and the conversations of the chosen project to one of its services, by
    /// its path; `None` shows everything again. A step of the history like any other, and gone
    /// with the project ([`Place::choose_project`]).
    pub fn set_service(&mut self, service: Option<String>, cx: &mut Context<Self>) {
        let service = service.filter(|path| !path.is_empty());
        self.go(|place| place.service = service, cx);
    }

    /// Opens a chat among the conversations. A chosen project stays when the chat is its own;
    /// else the chat's project takes its place, or all projects when nobody says whose it is.
    pub fn open_chat(&mut self, id: impl Into<SharedString>, project: Option<&str>, cx: &mut Context<Self>) {
        let (id, home) = (id.into(), self.home_of(project));
        self.go(
            |place| {
                place.show_conversations(ConvKind::Chats);
                place.hold(&home);
                place.chat = Some(id);
            },
            cx,
        );
    }

    /// Shows the page that starts a chat.
    pub fn new_chat(&mut self, cx: &mut Context<Self>) {
        self.go(
            |place| {
                place.show_conversations(ConvKind::Chats);
                place.chat = None;
            },
            cx,
        );
    }

    /// Shows Settings in the main window, on a page or on the one shown there last. The one way
    /// in for everything outside the rail: it also opens the main window, or brings it to the
    /// front, since the menu-bar panel and the app's menu ask while no window is open.
    pub fn select_settings(&mut self, page: impl Into<Option<SettingsPage>>, cx: &mut Context<Self>) {
        let page = page.into();
        self.go(|place| place.show_settings(page), cx);
        // Deferred there: a key or a menu command runs while its window is being updated.
        crate::app::open_main_window(cx);
    }

    /// The page of Settings that is on the screen: Settings is the place and the main window is
    /// seen. Everything that asks the engine or the command-line tool for a page of Settings asks
    /// this.
    pub fn settings_shown(&self) -> Option<SettingsPage> {
        self.place.settings_page().filter(|_| self.main_window_visible)
    }

    /// The main window is there: all that shows projects is in it, Settings too.
    fn shows_projects(&self) -> bool {
        self.main_window_visible
    }

    // What is on the screen. Everything that asks the engine for a page asks one of these, and
    // none compares sections itself: a question that is never true gives an empty page without
    // any error.

    /// The board or an issue of it is on the screen.
    pub fn shows_board(&self) -> bool {
        self.main_window_visible && self.place.is_board()
    }

    /// The issue whose page is on the screen.
    pub fn shows_issue(&self) -> Option<&SharedString> {
        self.place.open_issue().filter(|_| self.main_window_visible)
    }

    /// Settings > Board is on the screen: the columns of the chosen project's board are set there.
    pub fn shows_board_settings(&self) -> bool {
        self.settings_shown() == Some(SettingsPage::Board)
    }

    /// The reviews are on the screen: their list, one of them, or the page that starts one.
    pub fn shows_reviews(&self) -> bool {
        self.main_window_visible && self.place.is_reviews()
    }

    /// The chats are on the screen: their list, one of them, or the page that starts one.
    pub fn shows_chat(&self) -> bool {
        self.main_window_visible && self.place.is_chats()
    }

    /// The sessions of a project, or of all, are on the screen.
    pub fn shows_sessions(&self) -> bool {
        self.main_window_visible && self.place.is_sessions()
    }

    /// Workspaces are on the screen: a part of one, the page that says what a workspace is, or
    /// the team of a project.
    pub fn shows_workspaces(&self) -> bool {
        self.main_window_visible && (self.place.section == Section::Workspaces || self.place.is_team())
    }

    /// The head of a project is on the screen, with its button to invite people.
    pub fn shows_project(&self) -> bool {
        self.main_window_visible && self.place.project.is_some() && self.place.has_project_head()
    }

    /// This part of a workspace is on the screen.
    pub fn shows_workspace_part(&self, part: WorkspacePart) -> bool {
        self.main_window_visible && self.place.workspace_shown() == Some(part)
    }

    /// Settings > Team link is on the screen: the link of this computer is set there.
    pub fn shows_team_link(&self) -> bool {
        self.settings_shown() == Some(SettingsPage::Team)
    }

    /// The live sessions are on the screen.
    pub fn shows_live(&self) -> bool {
        self.main_window_visible && self.place.is_live()
    }

    /// The Dashboard's first page is on the screen.
    pub fn shows_dashboard(&self) -> bool {
        self.main_window_visible && self.place.section == Section::Overview
    }

    /// A view of the repository is on the screen.
    pub fn shows_repository(&self) -> bool {
        self.main_window_visible && self.place.repo().is_some()
    }

    /// This view of the repository is on the screen.
    pub fn shows_repo_tab(&self, tab: RepoTab) -> bool {
        self.main_window_visible && self.place.repo() == Some(tab)
    }

    /// The rows and the tabs of Projects are on the screen: they count the open issues and the
    /// reviews, also while another part is shown.
    pub fn shows_project_rows(&self) -> bool {
        self.main_window_visible && self.place.section.rail() == Rail::Projects
    }

    /// Wakes the projects poll when something shows them.
    fn ask_projects(&self) {
        if self.shows_projects() {
            let _ = self.projects_kick.unbounded_send(());
        }
    }

    /// Opens a project: its board, and marks it seen. For everything that names a project from
    /// outside the sidebar (the menu-bar panel, a badge, the search, the Dashboard).
    pub fn select_project(&mut self, id: impl Into<SharedString>, cx: &mut Context<Self>) {
        let id = id.into();
        self.mark_seen_quiet(&id);
        self.go(
            |place| {
                place.choose_project(Some(id));
                place.show_part(ProjectPart::Board);
                place.issue = None;
            },
            cx,
        );
        let _ = self.projects_kick.unbounded_send(());
    }

    /// Opens the sessions of a project and marks it seen: for the rows that say what its
    /// sessions do (the menu-bar panel, the projects of the Dashboard).
    pub fn select_project_sessions(&mut self, id: impl Into<SharedString>, cx: &mut Context<Self>) {
        let id = id.into();
        self.mark_seen_quiet(&id);
        self.go(
            |place| {
                place.choose_project(Some(id));
                place.show_conversations(ConvKind::Sessions);
                place.session = None;
            },
            cx,
        );
        let _ = self.projects_kick.unbounded_send(());
    }

    /// Opens the page that starts a review, on the project of an issue and with its work chosen:
    /// the pull request when one is open, else the worktree. Nothing is started; the user reads
    /// what is chosen and clicks Start there.
    pub fn start_review_of(
        &mut self,
        project: impl Into<SharedString>,
        pull_request: Option<i64>,
        worktree: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let project = project.into();
        let serial = self.review_of.as_ref().map_or(1, |wish| wish.serial + 1);
        self.review_of = Some(ReviewOf {
            serial,
            project: project.clone(),
            pull_request,
            worktree,
        });
        self.go(
            |place| {
                // Also from the board of all projects: the start page follows the chosen project.
                place.choose_project(Some(project));
                place.show_part(ProjectPart::Reviews);
                place.review = None;
            },
            cx,
        );
        // The place can be the same as before.
        cx.notify();
    }

    /// Shows what changed in a worktree of a project: Repository > Changes. Without a worktree,
    /// Changes finds the first that has any.
    pub fn show_changes(&mut self, project: impl Into<SharedString>, worktree: Option<String>, cx: &mut Context<Self>) {
        let project = project.into();
        self.review_worktree = worktree.map(|path| (project.clone(), path));
        self.go(
            |place| {
                place.choose_project(Some(project));
                place.show_repo(RepoTab::Changes);
            },
            cx,
        );
        // The place can be the same as before.
        cx.notify();
    }

    /// The worktree that Changes was opened for, once, when `project` is the one that is open.
    pub fn take_review_worktree(&mut self, project: Option<&SharedString>) -> Option<String> {
        self.review_worktree
            .take_if(|(wanted, _)| Some(&*wanted) == project)
            .map(|(_, path)| path)
    }

    /// Reads a session of the list of sessions, or none of them.
    pub fn read_session(&mut self, session: Option<SharedString>, cx: &mut Context<Self>) {
        self.go(
            |place| {
                place.show_conversations(ConvKind::Sessions);
                place.session = session;
            },
            cx,
        );
    }

    /// Shows a view of the chosen project's repository.
    pub fn set_repo_tab(&mut self, tab: RepoTab, cx: &mut Context<Self>) {
        self.go(|place| place.show_repo(tab), cx);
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

    /// The page has a list column, and it is shown: the user did not hide it, and the window has
    /// room for it beside what is open.
    pub fn shows_list(&self) -> bool {
        self.list_column().shown()
    }

    fn list_column(&self) -> ListColumn {
        ListColumn {
            has: self.place.has_list(),
            hidden: self.prefs.list_hidden,
            gives_way: self.narrow && self.place.has_open(),
            kept: self.list_kept,
        }
    }

    /// Called by the shell with the width of the main window, when it opens and when it changes.
    pub fn set_window_width(&mut self, width: f32, cx: &mut Context<Self>) {
        let narrow = width < theme::LIST_GIVES_WAY;
        if self.narrow != narrow {
            self.narrow = narrow;
            cx.notify();
        }
    }

    /// The main window is narrower than [`theme::LIST_GIVES_WAY`]: a list has no room beside
    /// what is read. Live then shows a session only once the user picked one.
    pub fn is_narrow(&self) -> bool {
        self.narrow
    }

    /// A column stands left of the page: its list, or the details of the open issue.
    pub fn has_first_column(&self) -> bool {
        self.shows_list() || (self.place.is_board() && self.place.issue.is_some())
    }

    /// Shows or hides the sidebar.
    pub fn toggle_sidebar(&mut self, cx: &mut Context<Self>) {
        self.update_prefs(|prefs| prefs.sidebar_hidden = !prefs.sidebar_hidden, cx);
    }

    /// Shows or hides the list column.
    pub fn toggle_list(&mut self, cx: &mut Context<Self>) {
        let (hidden, kept) = self.list_column().toggled();
        self.list_kept = kept;
        self.update_prefs(|prefs| prefs.list_hidden = hidden, cx);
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
                // What was opened in the meantime holds the place that is shown now.
                self.place
                    .settle(Known(self.projects.as_ref().map_or(&[], |all| &all.projects)));
                self.stay_with_repository();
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

/// The newest of `steps` that is another place than `now`. A project that was removed or went into
/// another one leaves steps that are the same place by now: a click on the arrow passes them over.
fn other_place(steps: &mut Vec<Place>, now: &Place, known: Known) -> Option<Place> {
    while let Some(mut place) = steps.pop() {
        place.settle(known);
        if place != *now {
            return Some(place);
        }
    }
    None
}

/// One move: `change` applied to the place, the place left behind kept for going back. False
/// when nothing changed, which is no step.
fn step(place: &mut Place, back: &mut Vec<Place>, forward: &mut Vec<Place>, change: impl FnOnce(&mut Place)) -> bool {
    let mut next = place.clone();
    change(&mut next);
    match next.section.rail() {
        Rail::Dashboard => next.page = next.section,
        Rail::Projects => next.work = next.section,
        _ => {}
    }
    if next == *place {
        return false;
    }
    back.push(std::mem::replace(place, next));
    if back.len() > HISTORY {
        back.remove(0);
    }
    forward.clear();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(change: impl FnOnce(&mut Place)) -> Place {
        let mut place = Place::default();
        change(&mut place);
        place
    }

    #[test]
    fn a_view_of_the_repository_is_kept_by_the_key_it_had_as_a_tab() {
        for tab in RepoTab::ALL {
            assert_eq!(RepoTab::from_key(tab.key()), Some(tab));
        }
        // The keys 0.5.5 wrote as `project_tab`; "Review" is called Changes now.
        let keys: Vec<&str> = RepoTab::ALL.into_iter().map(RepoTab::key).collect();
        assert_eq!(keys, ["review", "branches", "worktrees", "tables", "flame"]);
        assert_eq!(RepoTab::Changes.label(), "Changes");
        let wide: Vec<&str> = RepoTab::ALL
            .into_iter()
            .filter(|t| t.is_wide())
            .map(RepoTab::label)
            .collect();
        assert_eq!(wide, ["Database", "Flame graph"]);
    }

    #[test]
    fn only_conversations_and_reviews_have_a_list_column() {
        assert!(!Place::default().has_list(), "the board");
        assert!(!at(|p| p.issue = Some("i".into())).has_list(), "an open issue");
        for kind in ConvKind::ALL {
            let place = at(|p| p.show_conversations(kind));
            assert!(place.has_list() && place.has_kinds(), "{kind:?}");
            assert_eq!(place.conversation(), Some(kind));
        }
        let reviews = at(|p| p.show_part(ProjectPart::Reviews));
        assert!(reviews.has_list() && !reviews.has_kinds());
        // The repository never has one, whatever was read among the conversations before.
        for tab in RepoTab::ALL {
            let place = at(|p| {
                p.show_conversations(ConvKind::Sessions);
                p.session = Some("s".into());
                p.show_repo(tab);
            });
            assert!(!place.has_list() && !place.has_open(), "{tab:?}");
            assert_eq!(place.repo(), Some(tab));
            assert_eq!(place.conversation(), None);
        }
        for part in WorkspacePart::ALL {
            let place = at(|p| {
                p.show_conversations(ConvKind::Sessions);
                p.session = Some("s".into());
                p.show_workspace_part(part);
            });
            assert!(!place.has_list() && !place.has_open(), "{part:?}");
            assert_eq!(place.conversation(), None);
        }
        for page in Section::GROUPS.iter().flat_map(|(_, pages)| pages.iter().copied()) {
            assert!(!at(|p| p.section = page).has_list(), "{page:?}");
        }
        assert!(!at(|p| p.show_settings(None)).has_list());
    }

    #[test]
    fn the_rail_has_three_places_and_settings() {
        assert_eq!(Rail::TOP, [Rail::Dashboard, Rail::Projects, Rail::Workspaces]);
        assert_eq!(Rail::ALL.len(), Rail::TOP.len() + 1);
        assert_eq!(Rail::ALL.last(), Some(&Rail::Settings));
        let keys: Vec<&str> = Rail::ALL.into_iter().map(Rail::shortcut).collect();
        assert_eq!(keys, ["⌘1", "⌘2", "⌘3", "⌘,"]);
        let names: Vec<&str> = Rail::TOP.into_iter().map(Rail::label).collect();
        assert_eq!(names, ["Dashboard", "Projects", "Team"]);
        assert_eq!(Section::Projects.rail(), Rail::Projects);
        assert_eq!(
            Section::Repository.rail(),
            Rail::Projects,
            "a repository is a part of a project"
        );
        assert_eq!(Section::Workspaces.rail(), Rail::Workspaces);
        assert_eq!(Section::Settings.rail(), Rail::Settings);
        // The sidebar of the Dashboard lists each of its eight pages once.
        let pages: Vec<Section> = Section::GROUPS
            .iter()
            .flat_map(|(_, pages)| pages.iter().copied())
            .collect();
        assert_eq!(pages.len(), 8);
        assert!(pages.iter().all(|page| page.rail() == Rail::Dashboard));
        let rest = Section::ALL.into_iter().filter(|s| !pages.contains(s));
        assert!(rest.clone().all(|s| s.rail() != Rail::Dashboard));
        assert_eq!(rest.count(), 4);
        assert_eq!(Section::GROUPS[0], ("", [Section::Overview].as_slice()));
    }

    #[test]
    fn a_place_says_what_it_is() {
        let place = Place::default();
        assert!(place.is_board() && !place.is_reviews() && !place.is_chats());
        assert_eq!(place.label(), "Issues");
        assert_eq!(place.page, Section::Overview, "the Dashboard's first page");
        let chats = at(|p| p.show_conversations(ConvKind::Chats));
        assert!(chats.is_chats() && !chats.is_sessions() && !chats.is_live() && !chats.is_board());
        assert_eq!(chats.label(), "Chats");
        let live = at(|p| p.show_conversations(ConvKind::Live));
        assert!(live.is_live() && !live.is_chats());
        assert_eq!(at(|p| p.show_conversations(ConvKind::Sessions)).label(), "Sessions");
        assert_eq!(at(|p| p.show_part(ProjectPart::Reviews)).label(), "Reviews");
        // The kind is remembered under another icon, and is not the place there.
        let repo = at(|p| {
            p.show_conversations(ConvKind::Chats);
            p.show_repo(RepoTab::Changes);
        });
        assert!(!repo.is_chats() && !repo.is_board());
        assert_eq!(
            (repo.conversations, repo.part),
            (ConvKind::Chats, ProjectPart::Conversations)
        );
        assert_eq!(repo.label(), "Changes");
        assert_eq!(at(|p| p.section = Section::Rules).label(), "Rules");
        assert_eq!(at(|p| p.section = Section::Overview).label(), "Dashboard");
    }

    /// Something of the project `id`, or of the repository that is the project.
    fn home(id: &str) -> Home {
        Home {
            project: Some(SharedString::from(id.to_string())),
            repository: None,
        }
    }

    #[test]
    fn one_project_for_everything() {
        let mut place = at(|p| {
            p.project = Some("a".into());
            p.issue = Some("i".into());
            p.chat = Some("c".into());
            p.session = Some("s".into());
            p.live = Some("l".into());
            p.review = Some("r".into());
        });
        let before = place.clone();
        // The same project again changes nothing.
        place.choose_project(Some("a".into()));
        assert_eq!(place, before);
        // Something of the same project, or anything while all projects are shown, stays there.
        place.hold(&home("a"));
        assert_eq!(place, before);
        let mut all = at(|p| p.issue = Some("i".into()));
        all.hold(&home("b"));
        all.hold(&Home::default());
        assert_eq!((all.project.clone(), all.issue.clone()), (None, Some("i".into())));
        // Another project: what was open belonged to the one that is left. The part stays.
        place.show_part(ProjectPart::Reviews);
        place.choose_project(Some("b".into()));
        assert_eq!(place.project.as_deref(), Some("b"));
        assert_eq!(
            (&place.issue, &place.chat, &place.session, &place.live, &place.review),
            (&None, &None, &None, &None, &None)
        );
        assert_eq!(place.part, ProjectPart::Reviews);
        // Something of another project takes the chosen one's place; of nobody's, all projects.
        place.hold(&home("c"));
        assert_eq!(place.project.as_deref(), Some("c"));
        place.hold(&Home::default());
        assert_eq!(place.project, None);
    }

    /// The folder `shop` is open and has the repository `api`, which has the service `web`.
    fn opened() -> Vec<Project> {
        let one = |id: &str, holds: &[&str], services: &[&str]| Project {
            id: id.into(),
            opened: Some(!holds.is_empty()),
            holds: holds.iter().map(|id| id.to_string()).collect(),
            services: services
                .iter()
                .map(|path| crate::api::projects::Service {
                    name: path.to_string(),
                    path: path.to_string(),
                })
                .collect(),
            ..Default::default()
        };
        vec![
            one("shop", &["shop", "api"], &[]),
            one("api", &[], &["web"]),
            one("tried", &[], &[]),
        ]
    }

    #[test]
    fn a_row_of_the_sidebar_shows_its_issues_in_place_of_an_open_one() {
        let mut place = at(|p| {
            p.choose(Some("shop".into()), None, None);
            p.issue = Some("i".into());
        });
        // Also the row of the project that the issue is in.
        place.choose(Some("shop".into()), None, None);
        assert_eq!((place.project.as_deref(), &place.issue), (Some("shop"), &None));
        let mut all = at(|p| p.issue = Some("i".into()));
        all.choose(None, None, None);
        assert_eq!(all.issue, None);
    }

    #[test]
    fn what_is_there_no_more_is_not_chosen_any_more() {
        let projects = opened();
        let known = Known(&projects);
        let after = |project: &'static str, repository: Option<&'static str>, service: Option<&str>| {
            let mut place = at(|p| {
                p.choose(
                    Some(project.into()),
                    repository.map(Into::into),
                    service.map(Into::into),
                )
            });
            place.settle(known);
            (
                place.project.map(|id| id.to_string()).unwrap_or_default(),
                place.repository.map(|id| id.to_string()).unwrap_or_default(),
                place.service.unwrap_or_default(),
            )
        };
        let place = |project: &str, repository: &str, service: &str| {
            (project.to_string(), repository.to_string(), service.to_string())
        };
        assert_eq!(after("shop", Some("api"), Some("web")), place("shop", "api", "web"));
        // A repository by itself is the folder it lies in, with that repository chosen.
        assert_eq!(after("api", None, Some("web")), place("shop", "api", "web"));
        // The repository is gone, with its service; the service is gone.
        assert_eq!(after("shop", Some("gone"), Some("web")), place("shop", "", ""));
        assert_eq!(after("shop", Some("api"), Some("gone")), place("shop", "api", ""));
        assert_eq!(after("shop", None, Some("api")), place("shop", "", ""));
        // Nothing is known yet of a project that is not listed.
        assert_eq!(after("later", Some("api"), Some("web")), place("later", "api", "web"));
    }

    #[test]
    fn a_step_back_passes_over_what_is_the_same_place_by_now() {
        let projects = opened();
        let known = Known(&projects);
        let now = at(|p| p.choose(Some("shop".into()), Some("api".into()), None));
        let dashboard = at(|p| p.section = Section::Overview);
        // `api` was looked at by itself before its folder was opened.
        let mut steps = vec![dashboard.clone(), at(|p| p.choose(Some("api".into()), None, None))];
        assert_eq!(other_place(&mut steps, &now, known), Some(dashboard));
        assert_eq!(other_place(&mut steps, &now, known), None);
    }

    #[test]
    fn the_fade_is_named_by_the_page_and_not_by_what_is_read() {
        let key = |change: &dyn Fn(&mut Place)| at(change).enter_key();
        let chat = |id: &'static str| {
            move |p: &mut Place| {
                p.show_conversations(ConvKind::Chats);
                p.chat = Some(id.into());
            }
        };
        assert_eq!(key(&chat("a")), key(&chat("b")), "another chat of the list");
        assert_ne!(key(&chat("a")), key(&|p| p.show_conversations(ConvKind::Chats)));
        assert_ne!(
            key(&|_| {}),
            key(&|p| p.issue = Some("i".into())),
            "the board, an issue"
        );
        assert_ne!(key(&|_| {}), key(&|p| p.project = Some("a".into())), "another project");
        let mut keys: Vec<String> = Vec::new();
        for part in ProjectPart::ALL {
            keys.push(key(&|p| p.show_part(part)));
        }
        for kind in ConvKind::ALL {
            keys.push(key(&|p| p.show_conversations(kind)));
        }
        for tab in RepoTab::ALL {
            keys.push(key(&|p| p.show_repo(tab)));
        }
        for page in SettingsPage::ALL {
            keys.push(key(&|p| p.show_settings(Some(page))));
        }
        for part in WorkspacePart::ALL {
            keys.push(key(&|p| p.show_workspace_part(part)));
            keys.push(key(&|p| {
                p.show_workspace_part(part);
                p.workspace = Some("w".into());
            }));
        }
        keys.push(key(&Place::show_workspace_start));
        for page in Section::GROUPS.iter().flat_map(|(_, pages)| pages.iter().copied()) {
            keys.push(key(&|p| p.section = page));
        }
        let all = keys.len();
        keys.sort();
        keys.dedup();
        // Conversations as a part are the conversations of the first kind: one key twice.
        assert_eq!(keys.len(), all - 1);
    }

    #[test]
    fn settings_open_on_the_first_page_unless_one_is_asked_for() {
        let first = SettingsPage::ALL[0];
        assert_eq!(first, SettingsPage::Providers);
        let mut place = Place::default();
        assert_eq!(place.settings_page(), None, "the app does not start on Settings");
        place.show_settings(None);
        assert_eq!(place.settings_page(), Some(first));
        place.show_settings(Some(SettingsPage::Updates));
        assert_eq!(place.settings_page(), Some(SettingsPage::Updates));
        assert_eq!(place.label(), "Settings > Updates", "back and forward name the page");
        // The page is kept while the user is elsewhere.
        place.show_part(ProjectPart::Board);
        assert_eq!(place.settings_page(), None);
        place.show_settings(None);
        assert_eq!(
            place.settings_page(),
            Some(SettingsPage::Updates),
            "the page shown last"
        );
        place.show_settings(Some(SettingsPage::Review));
        assert_eq!(place.settings_page(), Some(SettingsPage::Review));
        assert!(!place.has_list());
        // The sidebar lists every page once, and Updates last.
        let listed: Vec<SettingsPage> = SettingsPage::GROUPS
            .iter()
            .flat_map(|(_, pages)| pages.iter().copied())
            .collect();
        assert_eq!(listed.len(), SettingsPage::ALL.len());
        assert!(SettingsPage::ALL.iter().all(|page| listed.contains(page)));
        assert_eq!(listed.last(), Some(&SettingsPage::Updates));
    }

    #[test]
    fn the_service_is_a_step_of_the_history_and_goes_with_the_project() {
        let (mut place, mut back, mut forward) = (Place::default(), Vec::new(), Vec::new());
        let mut go = |place: &mut Place, change: &dyn Fn(&mut Place)| step(place, &mut back, &mut forward, change);
        assert!(go(&mut place, &|p| p.choose_project(Some("a".into()))));
        assert!(go(&mut place, &|p| p.service = Some("apps/api".into())));
        assert!(
            !go(&mut place, &|p| p.service = Some("apps/api".into())),
            "the same one is no step"
        );
        assert_eq!(place.service.as_deref(), Some("apps/api"));
        // The page does not fade in again for it: the same page, narrowed.
        let narrowed = place.enter_key();
        assert!(go(&mut place, &|p| p.service = None));
        assert_eq!(place.enter_key(), narrowed);
        // A part of the same project keeps it; another project, or all of them, does not.
        assert!(go(&mut place, &|p| p.service = Some("apps/web".into())));
        assert!(go(&mut place, &|p| p.show_conversations(ConvKind::Sessions)));
        assert_eq!(place.service.as_deref(), Some("apps/web"));
        place.hold(&home("a"));
        assert_eq!(place.service.as_deref(), Some("apps/web"));
        assert!(go(&mut place, &|p| p.choose_project(Some("b".into()))));
        assert_eq!(place.service, None);
        assert!(go(&mut place, &|p| p.service = Some("svc".into())));
        assert!(go(&mut place, &|p| p.choose_project(None)));
        assert_eq!(place.service, None);
        // Back brings the project with the service it was narrowed to.
        drop(go);
        let before = back.pop().unwrap();
        assert_eq!(
            (before.project.as_deref(), before.service.as_deref()),
            (Some("b"), Some("svc"))
        );
    }

    #[test]
    fn the_open_issue_is_the_one_of_the_board() {
        let mut place = at(|p| p.issue = Some("i".into()));
        assert_eq!(place.open_issue().map(|id| id.as_ref()), Some("i"));
        // It is kept while the user is elsewhere, and is not open there.
        place.show_part(ProjectPart::Reviews);
        assert_eq!(place.open_issue(), None);
        place.show_settings(Some(SettingsPage::Board));
        assert_eq!(place.open_issue(), None);
        assert_eq!(place.label(), "Settings > Board");
        place.show_part(ProjectPart::Board);
        assert_eq!(place.open_issue().map(|id| id.as_ref()), Some("i"));
        place.issue = None;
        assert_eq!(place.open_issue(), None);
    }

    #[test]
    fn a_place_goes_with_the_issue_it_shows() {
        let shows = |issue: &str, project: &str| {
            at(|p| {
                p.choose_project(Some(project.to_string().into()));
                p.service = Some("api".into());
                p.issue = Some(issue.to_string().into());
            })
        };
        let mut it = shows("i", "old");
        assert!(it.follow("i", "old", &"new".into()));
        assert_eq!((it.project.as_deref(), it.service.as_deref()), (Some("new"), None));
        // Another issue of that project, and one that is somewhere else already.
        for mut other in [shows("j", "old"), shows("i", "third")] {
            let before = other.clone();
            assert!(!other.follow("i", "old", &"new".into()));
            assert_eq!(other, before);
        }
    }

    #[test]
    fn settings_is_a_step_of_the_history_like_any_other_place() {
        let (mut place, mut back, mut forward) = (Place::default(), Vec::new(), Vec::new());
        let mut go = |place: &mut Place, back: &mut Vec<Place>, change: &dyn Fn(&mut Place)| {
            step(place, back, &mut forward, change)
        };
        assert!(go(&mut place, &mut back, &|at| {
            at.show_part(ProjectPart::Board);
            at.issue = Some("i1".into());
        }));
        let board = place.clone();
        assert!(go(&mut place, &mut back, &|at| at.show_settings(Some(SettingsPage::Codex))));
        // The same place again is no step.
        assert!(!go(&mut place, &mut back, &|at| at.show_settings(None)));
        assert!(go(&mut place, &mut back, &|at| at.settings = SettingsPage::Proxy));
        assert_eq!(back.len(), 3);
        // Back leaves the page, then Settings, and finds the issue that was open.
        place = back.pop().unwrap();
        assert_eq!(place.settings_page(), Some(SettingsPage::Codex));
        place = back.pop().unwrap();
        assert_eq!(place, board);
        // A page of the Dashboard is remembered for its icon; no other icon takes its place.
        assert!(go(&mut place, &mut back, &|at| at.section = Section::Rules));
        assert!(go(&mut place, &mut back, &|at| at.show_settings(None)));
        assert!(go(&mut place, &mut back, &|at| at.show_repo(RepoTab::Tables)));
        assert!(go(&mut place, &mut back, &|at| at.show_conversations(ConvKind::Live)));
        assert_eq!(place.page, Section::Rules);
        for n in 0..HISTORY + 5 {
            go(&mut place, &mut back, &|at| at.issue = Some(n.to_string().into()));
        }
        assert_eq!(back.len(), HISTORY);
    }

    #[test]
    fn the_list_gives_way_in_a_narrow_window_and_one_press_brings_it_back() {
        let column = |hidden, gives_way, kept| ListColumn {
            has: true,
            hidden,
            gives_way,
            kept,
        };
        // A wide window: the user's choice alone.
        assert!(column(false, false, false).shown());
        assert!(!column(true, false, false).shown());
        assert_eq!(column(false, false, false).toggled(), (true, false));
        assert_eq!(column(true, false, false).toggled(), (false, false));
        // A narrow one with something open: hidden by itself, and never saved as the user's choice.
        let narrow = column(false, true, false);
        assert!(!narrow.shown());
        assert_eq!(narrow.toggled(), (false, true));
        assert!(column(false, true, true).shown());
        assert_eq!(column(false, true, true).toggled(), (false, false));
        // Every press changes what is seen, also after the user had hidden it in a wide window.
        for hidden in [false, true] {
            for gives_way in [false, true] {
                for kept in [false, true] {
                    let before = column(hidden, gives_way, kept);
                    let (hidden, kept) = before.toggled();
                    assert_ne!(column(hidden, gives_way, kept).shown(), before.shown(), "{before:?}");
                }
            }
        }
        // A page without a list has none, whatever is pressed, and a press there changes
        // nothing: the list of Conversations is not hidden from the board.
        let none = ListColumn { has: false, ..narrow };
        assert!(!none.shown());
        for hidden in [false, true] {
            for kept in [false, true] {
                let none = ListColumn {
                    has: false,
                    ..column(hidden, false, kept)
                };
                assert_eq!(none.toggled(), (hidden, kept));
            }
        }
        // The tab "Issues" leads to the board, also from an issue (one that is gone too); the
        // other tabs keep what is open.
        let mut place = Place {
            issue: Some("i1".into()),
            review: Some("r1".into()),
            ..Place::default()
        };
        place.show_part_from_tab(ProjectPart::Reviews);
        assert_eq!((place.issue.is_some(), place.review.is_some()), (true, true));
        place.show_part_from_tab(ProjectPart::Board);
        assert!(place.is_board() && place.issue.is_none() && place.open_issue().is_none());
        // What counts as open beside the list.
        let conversations = |kind, change: &dyn Fn(&mut Place)| {
            at(|p| {
                p.show_conversations(kind);
                change(p);
            })
        };
        assert!(
            !conversations(ConvKind::Chats, &|_| {}).has_open(),
            "the page that starts a chat"
        );
        assert!(conversations(ConvKind::Chats, &|p| p.chat = Some("c".into())).has_open());
        assert!(!conversations(ConvKind::Sessions, &|p| p.project = Some("p".into())).has_open());
        assert!(conversations(ConvKind::Sessions, &|p| p.session = Some("s".into())).has_open());
        // A chat that was read stays behind the sessions: it is not what is open there.
        assert!(!conversations(ConvKind::Sessions, &|p| p.chat = Some("c".into())).has_open());
        assert!(
            !conversations(ConvKind::Live, &|_| {}).has_open(),
            "the first one is shown unasked"
        );
        assert!(conversations(ConvKind::Live, &|p| p.live = Some("s".into())).has_open());
        let reviews = |change: &dyn Fn(&mut Place)| {
            at(|p| {
                p.show_part(ProjectPart::Reviews);
                change(p);
            })
        };
        assert!(!reviews(&|_| {}).has_open(), "the page that starts a review");
        assert!(reviews(&|p| p.review = Some("r".into())).has_open());
        assert!(
            !at(|p| p.issue = Some("i".into())).has_open(),
            "an issue has no list beside it"
        );
    }

    fn prefs(json: &str) -> Prefs {
        coerce(&serde_json::from_str::<Value>(json).unwrap())
    }

    #[test]
    fn a_file_of_0_5_5_opens_the_matching_place() {
        let saved = |json: &str| Place::saved(&prefs(json));
        // Its board, with the project the board had, which was not the project of its sessions.
        let board = saved(r#"{"section":"board","project":"p1","board":"p2","project_tab":"flame"}"#);
        assert!(board.is_board());
        assert_eq!(board.project.as_deref(), Some("p2"));
        assert_eq!(board.repo_tab, RepoTab::Flame, "the tab is kept for Repository");
        let all = saved(r#"{"section":"board","project":"p1"}"#);
        assert!(all.is_board());
        assert_eq!(all.project, None, "the board of every project");
        // Chat, Live and Code review listed every project at the start.
        let chat = saved(r#"{"section":"chat","project":"p1","chats":true}"#);
        assert!(chat.is_chats());
        assert_eq!(chat.project, None);
        let live = saved(r#"{"section":"live","project":"p1"}"#);
        assert!(live.is_live());
        assert_eq!(live.project, None);
        let reviews = saved(r#"{"section":"reviews","board":"p2"}"#);
        assert!(reviews.is_reviews());
        assert_eq!(reviews.project, None);
        // Projects with a project was that project and its tabs; without one, every session.
        let project = saved(r#"{"section":"projects","project":"p1","project_tab":"review"}"#);
        assert_eq!(project.repo(), Some(RepoTab::Changes));
        assert_eq!(project.project.as_deref(), Some("p1"));
        let sessions = saved(r#"{"section":"projects"}"#);
        assert!(sessions.is_sessions());
        assert_eq!(sessions.project, None);
        // The pages of the Overview are the pages of the Dashboard.
        let rules = saved(r#"{"section":"rules","project":"p1","board":"p2"}"#);
        assert_eq!((rules.section, rules.page), (Section::Rules, Section::Rules));
        assert_eq!(rules.project.as_deref(), Some("p1"));
        assert!(saved(r#"{"section":"overview"}"#).section == Section::Overview);
    }

    #[test]
    fn the_folded_groups_of_the_sidebar_are_kept_and_an_older_file_still_reads() {
        // A file of 0.6.0 names no group: nothing is lost of it, and no group is named.
        let old = prefs(r#"{"look":"dark","sidebar_hidden":true,"seen":{"p1":7}}"#);
        assert!(old.sidebar_folded.is_empty());
        assert!(old.sidebar_hidden && old.seen["p1"] == 7);
        // What is folded comes back through the file.
        let mut kept = old.clone();
        kept.sidebar_folded.insert("Services".into(), true);
        kept.sidebar_folded.insert("Deleted folders".into(), false);
        let read = prefs(&serde_json::to_string(&kept).unwrap());
        assert_eq!(read, kept);
        assert_eq!(read.sidebar_folded.get("Services"), Some(&true));
        // Something else than yes or no for a group does not take the rest of the file with it.
        let odd = prefs(r#"{"sidebar_hidden":true,"sidebar_folded":"all"}"#);
        assert!(odd.sidebar_hidden && odd.sidebar_folded.is_empty());
    }

    #[test]
    fn a_workspace_is_a_choice_of_its_own_beside_the_project() {
        let mut place = at(|p| {
            p.project = Some("a".into());
            p.issue = Some("i".into());
            p.choose_workspace("w1");
        });
        assert_eq!(place.workspace_shown(), Some(WorkspacePart::Chat), "the first part");
        assert_eq!(place.label(), "Team > Chat");
        assert!(!place.is_board() && place.open_issue().is_none());
        // Another workspace stays on the part that is shown.
        place.show_workspace_part(WorkspacePart::People);
        place.choose_workspace("w2");
        assert_eq!(
            (place.workspace.as_deref(), place.workspace_shown()),
            (Some("w2"), Some(WorkspacePart::People))
        );
        assert_eq!(place.label(), "Team > People");
        // Another project changes nothing of it, and it changes nothing of the project.
        assert_eq!(
            (place.project.as_deref(), place.issue.as_deref()),
            (Some("a"), Some("i"))
        );
        place.choose_project(Some("b".into()));
        assert_eq!(place.workspace.as_deref(), Some("w2"));
        // The page without a workspace keeps the one that was chosen, and shows no part of it.
        place.show_workspace_start();
        assert_eq!((place.workspace_shown(), place.label().as_str()), (None, "Team"));
        assert_eq!(place.workspace.as_deref(), Some("w2"));
        place.choose_workspace("w2");
        assert_eq!(place.workspace_shown(), Some(WorkspacePart::People));
        // It is not the place while another icon of the rail shows.
        place.show_repo(RepoTab::Branches);
        assert_eq!(place.workspace_shown(), None);
        // The tab of a project shows the parts itself; Team in the rail leads out of it.
        place.show_part(ProjectPart::Team);
        place.show_workspace_part(WorkspacePart::Branches);
        assert!(place.is_team());
        place.show_team();
        assert!(!place.is_team());
        assert_eq!(
            (place.section.rail(), place.workspace_shown()),
            (Rail::Workspaces, Some(WorkspacePart::Branches))
        );
        // Back and Forward go through it as through every place.
        let (mut place, mut back, mut forward) = (Place::default(), Vec::new(), Vec::new());
        assert!(step(&mut place, &mut back, &mut forward, |p| p.choose_workspace("w1")));
        assert!(!step(&mut place, &mut back, &mut forward, |p| p.choose_workspace("w1")));
        assert!(step(&mut place, &mut back, &mut forward, |p| p
            .show_workspace_part(WorkspacePart::Branches)));
        assert_eq!(back.len(), 2);
        assert!(back[0].is_board());
    }

    #[test]
    fn a_branch_is_open_on_the_page_of_its_workspace_and_nowhere_else() {
        let mut place = at(|p| p.show_branch("w1", "b1", &Of::Member("ab12".into())));
        assert_eq!((place.open_branch(), place.workspace_of.as_str()), (Some("b1"), "ab12"));
        assert_eq!(place.label(), "Team > Branches");
        assert_ne!(place.enter_key(), at(|p| p.choose_workspace("w1")).enter_key());
        // The row of the sidebar opens the list, and so does another workspace.
        place.show_workspace_part(WorkspacePart::Branches);
        assert_eq!((place.open_branch(), place.workspace_of.as_str()), (None, ""));
        place.show_branch("w1", "b1", &Of::Together);
        assert_eq!(place.workspace_of, "", "the branch itself needs no name");
        place.choose_workspace("w2");
        assert_eq!(place.open_branch(), None);
        place.show_branch("w2", "b2", &Of::Together);
        // Another icon of the rail keeps it for the way back.
        place.show_repo(RepoTab::Changes);
        assert_eq!(place.open_branch(), None);
        assert_eq!(place.workspace_branch.as_deref(), Some("b2"));
    }

    #[test]
    fn a_worktree_of_a_member_is_open_under_people_and_nowhere_else() {
        let worktree = WorktreeOf {
            member: "ab12".into(),
            repo: "r_web".into(),
            name: "web".into(),
        };
        let people = at(|p| p.show_worktree("w1", worktree.clone()));
        assert_eq!(people.open_worktree(), Some(&worktree));
        assert_eq!((people.label().as_str(), people.open_branch()), ("Team > People", None));
        let mut place = people.clone();
        place.show_workspace_part(WorkspacePart::People);
        assert_eq!(place.open_worktree(), None, "the row of the sidebar opens the members");
        assert_ne!(place.enter_key(), people.enter_key(), "another page");
        // Another workspace, a branch, another icon of the rail.
        for leave in [
            (|p: &mut Place| p.choose_workspace("w2")) as fn(&mut Place),
            |p| p.show_branch("w1", "b1", &Of::Together),
            |p| p.show_repo(RepoTab::Changes),
        ] {
            let mut place = people.clone();
            leave(&mut place);
            assert_eq!(place.open_worktree(), None);
        }
        // Back leads to the members, and Forward to it again.
        let (mut place, mut back, mut forward) = (Place::default(), Vec::new(), Vec::new());
        step(&mut place, &mut back, &mut forward, |p| {
            p.show_workspace_part(WorkspacePart::People)
        });
        assert!(step(&mut place, &mut back, &mut forward, |p| p
            .show_worktree("w1", worktree.clone())));
        assert_eq!(back.last().and_then(|p| p.open_worktree()), None);
        assert_eq!(back.last().unwrap().workspace_part, WorkspacePart::People);
    }

    #[test]
    fn what_was_read_of_a_channel_is_kept_and_an_older_file_still_reads() {
        let old = prefs(r#"{"look":"dark","seen":{"p1":7}}"#);
        assert!(old.team_seen.is_empty());
        let mut kept = old.clone();
        kept.team_seen.insert("w_cart".into(), 15);
        let read = prefs(&serde_json::to_string(&kept).unwrap());
        assert_eq!(read, kept);
        assert_eq!(read.team_seen.get("w_cart"), Some(&15));
        let odd = prefs(r#"{"sidebar_hidden":true,"team_seen":[1,2]}"#);
        assert!(odd.sidebar_hidden && odd.team_seen.is_empty());
    }

    #[test]
    fn a_place_comes_back_as_it_was_saved() {
        let mut places = vec![Place::default()];
        for part in ProjectPart::ALL {
            places.push(at(|p| p.show_part(part)));
        }
        for kind in ConvKind::ALL {
            places.push(at(|p| p.show_conversations(kind)));
        }
        for tab in RepoTab::ALL {
            places.push(at(|p| p.show_repo(tab)));
        }
        for page in Section::GROUPS.iter().flat_map(|(_, pages)| pages.iter().copied()) {
            places.push(at(|p| p.section = page));
        }
        for part in WorkspacePart::ALL {
            places.push(at(|p| p.show_workspace_part(part)));
            places.push(at(|p| {
                p.show_workspace_part(part);
                p.workspace = Some("w1".into());
            }));
        }
        for mut place in places {
            for project in [None, Some("p1")] {
                // All projects together have no team.
                if project.is_none() && place.part == ProjectPart::Team {
                    continue;
                }
                place.project = project.map(SharedString::from);
                match place.section.rail() {
                    Rail::Dashboard => place.page = place.section,
                    Rail::Projects => place.work = place.section,
                    _ => {}
                }
                let mut prefs = Prefs::default();
                place.keep(&mut prefs);
                // Through the file, as the app reads it.
                let text = serde_json::to_string(&prefs).unwrap();
                let read = Place::saved(&self::prefs(&text));
                assert_eq!(read, place, "{text}");
                assert_eq!(
                    prefs.board, prefs.project,
                    "an older app finds the project of its board"
                );
            }
        }
        // What is read is not saved: the app opens on the list, not on a chat of last week.
        let mut prefs = Prefs::default();
        at(|p| {
            p.show_conversations(ConvKind::Chats);
            p.chat = Some("c".into());
            p.issue = Some("i".into());
        })
        .keep(&mut prefs);
        let read = Place::saved(&prefs);
        assert!(read.is_chats());
        assert_eq!((read.chat, read.issue), (None, None));
        assert!(prefs.chats, "chats were opened: from now on the app may ask for them");
    }

    #[test]
    fn the_app_never_starts_on_settings_and_an_unknown_key_opens_the_first_place() {
        let saved = |json: &str| Place::saved(&prefs(json));
        assert_eq!(saved("{}").section, Section::Projects);
        assert!(saved("{}").is_board());
        for key in ["settings", "from a newer app", ""] {
            let place = saved(&format!(r#"{{"section":"{key}"}}"#));
            assert!(place.is_board(), "{key}");
        }
        // Settings does not take the place that was saved before it was opened.
        let mut prefs = Prefs::default();
        at(|p| p.show_repo(RepoTab::Branches)).keep(&mut prefs);
        at(|p| {
            p.show_repo(RepoTab::Branches);
            p.show_settings(Some(SettingsPage::Codex));
        })
        .keep(&mut prefs);
        assert_eq!(prefs.section.as_deref(), Some("repository"));
        // Keys nobody knows fall back, each on its own, without a panic.
        let odd = saved(
            r#"{"section":"projects","part":"kanban","conversations":"mail","project_tab":"graph","project":""}"#,
        );
        assert_eq!(odd.repo_tab, RepoTab::Changes);
        assert_eq!(odd.project, None);
        // An unknown part is no part: the file reads as one of 0.5.5.
        assert!(odd.is_sessions());
        let wrong = saved(r#"{"section":7,"part":[],"conversations":{},"project":3}"#);
        assert!(wrong.is_board());
        // Of a workspace too: its first part, and whichever the engine lists before the others.
        let odd = saved(r#"{"section":"workspaces","workspace":"","workspace_part":"calls"}"#);
        assert_eq!(
            (odd.workspace_shown(), odd.workspace),
            (Some(WorkspacePart::Chat), None)
        );
        // The page without a workspace is not kept: the app opens on the one shown before it.
        let mut prefs = Prefs::default();
        at(|p| {
            p.choose_workspace("w1");
            p.show_workspace_start();
        })
        .keep(&mut prefs);
        let read = Place::saved(&prefs);
        assert_eq!(
            (read.workspace_shown(), read.workspace.as_deref()),
            (Some(WorkspacePart::Chat), Some("w1"))
        );
    }

    #[test]
    fn a_file_that_shows_the_team_of_a_project_opens_its_tab() {
        let saved = |json: &str| Place::saved(&prefs(json));
        // 0.8.0 wrote it too: the team was a part of the project there as well.
        let team = saved(r#"{"section":"projects","part":"team","project":"p1"}"#);
        assert!(team.is_team() && team.has_project_head());
        assert_eq!(team.project.as_deref(), Some("p1"));
        // All projects together have no team: the board.
        let all = saved(r#"{"section":"projects","part":"team"}"#);
        assert!(all.is_board() && !all.is_team());
        // The part alone says nothing while another view was shown.
        let repo = saved(r#"{"section":"repository","part":"team","project":"p1"}"#);
        assert_eq!(repo.repo(), Some(RepoTab::Changes));
    }

    #[test]
    fn nobody_asks_for_chats_before_they_were_opened_once() {
        // A new install, and one that comes from 0.5.5 without ever having opened Chat:
        // Conversations begins with the sessions, which start nothing.
        let fresh = Place::saved(&Prefs::default());
        assert!(fresh.is_board());
        assert_eq!(fresh.conversations, ConvKind::Sessions);
        let mut prefs = Prefs::default();
        fresh.keep(&mut prefs);
        assert!(!prefs.chats, "the board is not the chats");
        let mut place = fresh.clone();
        place.show_part(ProjectPart::Conversations);
        place.keep(&mut prefs);
        assert!(!prefs.chats, "nor are the sessions");
        place.show_conversations(ConvKind::Live);
        place.keep(&mut prefs);
        assert!(!prefs.chats);
        // The user picks Chats: from then on, and after a restart, chats are asked for.
        place.show_conversations(ConvKind::Chats);
        place.keep(&mut prefs);
        assert!(prefs.chats);
        place.show_part(ProjectPart::Board);
        place.keep(&mut prefs);
        assert!(prefs.chats, "it stays");
        // One who used Chat in 0.5.5 finds the chats first.
        let used = Place::saved(&self::prefs(r#"{"section":"overview","chats":true}"#));
        assert_eq!(used.conversations, ConvKind::Chats);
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
    fn every_saved_key_round_trips() {
        for section in Section::ALL {
            assert_eq!(Section::from_key(section.key()), Some(section));
        }
        for tab in RepoTab::ALL {
            assert_eq!(RepoTab::from_key(tab.key()), Some(tab));
        }
        for part in ProjectPart::ALL {
            assert_eq!(ProjectPart::from_key(part.key()), Some(part));
        }
        for kind in ConvKind::ALL {
            assert_eq!(ConvKind::from_key(kind.key()), Some(kind));
        }
        for part in WorkspacePart::ALL {
            assert_eq!(WorkspacePart::from_key(part.key()), Some(part));
        }
        assert_eq!(WorkspacePart::from_key("nope"), None);
        assert_eq!(Section::from_key("nope"), None);
        assert_eq!(ProjectPart::from_key("nope"), None);
        assert_eq!(ConvKind::from_key("nope"), None);
        // The sections 0.5.5 had and this version has not are no sections: `Place::saved` reads them.
        for old in ["chat", "live", "board", "reviews"] {
            assert_eq!(Section::from_key(old), None, "{old}");
        }
    }
}
