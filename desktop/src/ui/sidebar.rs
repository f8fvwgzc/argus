//! The sidebar of the main window, next to the rail of icons (`rail.rs`): what the chosen icon
//! has, and at its foot what the proxy is doing (DESIGN.md section 2). ⌘B hides it; the rail stays.
//!
//! ```text
//! ● ● ●  ▯ ‹ ›              the title strip: the shell draws hide, back, forward over it
//!
//!  shop-mono            ···   Projects and Repository: the chosen project, or "All projects";
//!                             the menu of a project: Rename, Services, Remove from Argus
//!  ▥ Board              9     its open issues
//!  ▭ Conversations  2 live    its sessions that run or wait
//!  ⑂ Reviews            1
//!  ⌄ Services                 only for a project that has services (a monorepo): a click narrows
//!     ▦ All services          its board and its sessions to one, a second click shows all again
//!     ◇ api             3     its open issues
//!  ⌄ Projects                 every project; a click chooses it and stays on the page
//!     ▦ All projects
//!     ▢ shop-mono   ●  24
//!     ▢ frontend-app    7
//!  + New project              a sheet: a folder becomes a project (`projects/manage.rs`)
//!
//!  ● Argus is not running     only while there is something to say
//! ```
//!
//! | icon       | rows                                                    | groups                       |
//! |------------|---------------------------------------------------------|------------------------------|
//! | Projects   | Board, Conversations, Reviews                           | Services, Projects, Deleted folders |
//! | Repository | Worktrees, Branches, Changes, Tables, Flame graph       | the same, without "All"      |
//! | Dashboard  | Dashboard                                               | Activity, Savings, Graph     |
//! | Settings   | none                                                    | the three groups of its pages |
//!
//! The project is ONE for Projects and Repository ([`Place::project`]): choosing it under one icon
//! chooses it under the other.

use std::collections::HashSet;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::spinner::Spinner;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, Sizable as _, Size, h_flex, v_flex};

use super::board::BoardData;
use super::parts::{self, SidebarRow};
use super::projects::{fixtures, manage, service, style};
use super::reviewer::ReviewData;
use super::{icons, settings, widgets};
use crate::api::OLDER_ENGINE;
use crate::api::projects::Project;
use crate::cli::{DaemonAction, UpdateCheck};
use crate::state::{AppState, Connection, Place, ProjectPart, Rail, RepoTab, Section, SettingsPage};
use crate::theme::{self, Palette};

/// Groups that can be folded.
const PROJECTS: &str = "Projects";
const SERVICES: &str = "Services";
const GONE: &str = "Deleted folders";

/// The sidebar.
pub struct Sidebar {
    state: Entity<AppState>,
    /// For the open issues behind Board.
    board: Entity<BoardData>,
    /// For the number behind Reviews.
    reviews: Entity<ReviewData>,
    /// Groups that are folded.
    folded: HashSet<&'static str>,
    _subscriptions: Vec<Subscription>,
}

impl Sidebar {
    pub fn new(
        state: Entity<AppState>,
        board: Entity<BoardData>,
        reviews: Entity<ReviewData>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&board, |_, _, cx| cx.notify()),
            cx.observe(&reviews, |_, _, cx| cx.notify()),
        ];
        Self {
            state,
            board,
            reviews,
            folded: HashSet::from([GONE]),
            _subscriptions: subscriptions,
        }
    }

    /// A row that changes the place.
    fn row(
        &self,
        id: impl Into<SharedString>,
        row: SidebarRow,
        go: impl Fn(&mut Place) + 'static,
        p: &Palette,
    ) -> AnyElement {
        let state = self.state.clone();
        row.build(id.into(), p)
            .on_click(move |_, _, cx| state.update(cx, |s, cx| s.go(&go, cx)))
            .into_any_element()
    }

    /// A group that folds, with its rows.
    fn group(&self, name: &'static str, rows: Vec<AnyElement>, p: &Palette, cx: &Context<Self>) -> Option<AnyElement> {
        if rows.is_empty() {
            return None;
        }
        let open = !self.folded.contains(name);
        let head = parts::group_header(SharedString::from(format!("group-{name}")), name, open, p).on_click(
            cx.listener(move |this, _, _, cx| {
                if !this.folded.remove(name) {
                    this.folded.insert(name);
                }
                cx.notify();
            }),
        );
        Some(
            v_flex()
                .flex_none()
                .gap(px(2.))
                .child(head)
                .when(open, |s| s.children(rows))
                .into_any_element(),
        )
    }

    /// The Projects group and the one of the deleted folders: one row per project, and before
    /// them "All projects" where the page can show all. A click chooses the project and stays on
    /// the page. `count` is the number behind a name.
    fn project_groups(
        &self,
        with_all: bool,
        count: impl Fn(&Project) -> i64,
        p: &Palette,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let state = self.state.read(cx);
        let chosen = state.chosen_project();
        let (mut there, mut gone) = (Vec::new(), Vec::new());
        for project in state.projects_sorted() {
            let id: SharedString = project.id.clone().into();
            let mark = (project.running > 0 || project.waiting > 0).then(|| {
                style::dot(
                    SharedString::from(format!("sidebar-dot-{id}")),
                    state.project_dot(project).into(),
                    style::DOT,
                    p,
                )
            });
            let tip = project_tip(project);
            let row = SidebarRow::new(icons::folder(), project.name.clone(), chosen == Some(&id))
                .sub()
                .count(count(project))
                .mark(mark);
            let app = self.state.clone();
            let row = row
                .build(SharedString::from(format!("sidebar-project-{id}")), p)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(move |_, _, cx| app.update(cx, |s, cx| s.choose_project(Some(id.clone()), cx)))
                .into_any_element();
            if project.missing {
                gone.push(row);
            } else {
                there.push(row);
            }
        }
        if with_all && !(there.is_empty() && gone.is_empty()) {
            let app = self.state.clone();
            let all = SidebarRow::new(icons::layout_grid(), "All projects", chosen.is_none())
                .sub()
                .build("sidebar-project-all", p)
                .on_click(move |_, _, cx| app.update(cx, |s, cx| s.choose_project(None, cx)))
                .into_any_element();
            there.insert(0, all);
        }
        // "New project" stands under the group, also while it is folded or empty.
        let app = self.state.clone();
        let new = SidebarRow::new(icons::plus(), "New project", false)
            .build("sidebar-project-new", p)
            .tooltip(|window, cx| Tooltip::new("Make a project of a folder").build(window, cx))
            .on_click(move |_, window, cx| manage::open_new(&app, window, cx))
            .into_any_element();
        let mut groups = Vec::new();
        groups.extend(self.group(PROJECTS, there, p, cx));
        groups.push(new);
        groups.extend(self.group(GONE, gone, p, cx));
        groups
    }

    /// The services of the chosen project, when it has any: "All services", then one row each
    /// with its open issues. A click narrows the board and the sessions to it
    /// ([`AppState::set_service`]); a second click on the same row shows all again.
    fn services(&self, p: &Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let project = state.current_project().filter(|project| project.has_services())?;
        let chosen = state.place.service.as_deref();
        let open = service::open_issues(self.board.read(cx).issues(), &project.id, &project.services);
        let app = self.state.clone();
        let all = SidebarRow::new(icons::layout_grid(), "All services", chosen.is_none())
            .sub()
            .build("sidebar-service-all", p)
            .on_click(move |_, _, cx| app.update(cx, |s, cx| s.set_service(None, cx)))
            .into_any_element();
        let mut rows = vec![all];
        for (service, open) in project.services.iter().zip(open) {
            let (app, path, tip) = (self.state.clone(), service.path.clone(), service.path.clone());
            let to = service::toggled(chosen, &path);
            let row = SidebarRow::new(icons::cube(), service.name.clone(), chosen == Some(path.as_str()))
                .sub()
                .count(open as i64)
                .build(SharedString::from(format!("sidebar-service-{path}")), p)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(move |_, _, cx| app.update(cx, |s, cx| s.set_service(to.clone(), cx)))
                .into_any_element();
            rows.push(row);
        }
        self.group(SERVICES, rows, p, cx)
    }

    /// The menu behind the name of the chosen project: Rename, Services, and for a project the
    /// user made, Remove from Argus. Each opens its sheet (`projects/manage.rs`).
    fn project_menu(&self, cx: &App) -> Option<AnyElement> {
        let state = self.state.read(cx);
        if !matches!(state.place.section.rail(), Rail::Projects | Rail::Repository) {
            return None;
        }
        let project = state.current_project()?;
        let (app, id, made) = (self.state.clone(), project.id.clone(), project.made);
        type Open = fn(&Entity<AppState>, &str, &mut Window, &mut App);
        let menu = parts::icon_button("sidebar-project-menu", icons::more(), "Rename, services").dropdown_menu(
            move |menu, _, _| {
                let item = |name: &'static str, open: Open| {
                    let (app, id) = (app.clone(), id.clone());
                    PopupMenuItem::new(name).on_click(move |_, window, cx| open(&app, &id, window, cx))
                };
                let menu = menu
                    .item(item("Rename", manage::open_rename))
                    .item(item("Services", manage::open_services));
                if made {
                    menu.separator().item(item("Remove from Argus", manage::ask_remove))
                } else {
                    menu
                }
            },
        );
        Some(menu.into_any_element())
    }

    /// The rows over the groups, and the groups.
    fn rows(&self, p: &Palette, cx: &Context<Self>) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let state = self.state.read(cx);
        let place = &state.place;
        match place.section.rail() {
            Rail::Projects => {
                let chosen = state.chosen_project().map(|id| id.as_ref());
                let board = self.board.read(cx);
                let issues = match chosen {
                    Some(id) => board.open_count(id),
                    None => board.issues().iter().filter(|i| i.is_open()).count(),
                };
                let reviews = self.reviews.read(cx).reviews();
                let reviews = reviews
                    .iter()
                    .filter(|r| chosen.is_none_or(|id| r.project_id == id))
                    .count();
                let live: i64 = match state.current_project() {
                    Some(project) => project.running + project.waiting,
                    None if chosen.is_some() => 0,
                    None => state.projects_sorted().iter().map(|p| p.running + p.waiting).sum(),
                };
                let rows = ProjectPart::ALL.map(|part| {
                    let row = SidebarRow::new(part_icon(part), part.label(), part == place.part);
                    let row = match part {
                        ProjectPart::Board => row.count(issues as i64),
                        ProjectPart::Conversations => row.mark(live_words(live).map(|words| {
                            div()
                                .flex_none()
                                .text_size(theme::LABEL)
                                .text_color(p.dim)
                                .font_features(theme::tabular())
                                .child(words)
                                .into_any_element()
                        })),
                        ProjectPart::Reviews => row.count(reviews as i64),
                    };
                    self.row(
                        format!("part-{}", part.key()),
                        row,
                        move |at| at.show_part_from_sidebar(part),
                        p,
                    )
                });
                let mut groups: Vec<AnyElement> = self.services(p, cx).into_iter().collect();
                groups.extend(self.project_groups(true, |project| project.sessions, p, cx));
                (rows.into(), groups)
            }
            Rail::Repository => {
                let worktrees = state.current_project().map_or(0, |project| project.worktrees);
                let rows = RepoTab::ALL.map(|tab| {
                    let row = SidebarRow::new(repo_icon(tab), tab.label(), tab == place.repo_tab);
                    let row = match tab {
                        RepoTab::Worktrees => row.count(worktrees),
                        _ => row,
                    };
                    self.row(format!("repo-{}", tab.key()), row, move |at| at.show_repo(tab), p)
                });
                (
                    rows.into(),
                    self.project_groups(false, |project| project.worktrees, p, cx),
                )
            }
            Rail::Dashboard => {
                let row = |page: Section| {
                    let row = SidebarRow::new(page_icon(page), page.label(), page == place.section);
                    self.row(format!("page-{}", page.key()), row, move |at| at.section = page, p)
                };
                let (mut first, mut groups) = (Vec::new(), Vec::new());
                for (name, pages) in Section::GROUPS {
                    let rows = pages.iter().map(|&page| row(page));
                    if name.is_empty() {
                        first.extend(rows);
                    } else {
                        groups.push(
                            v_flex()
                                .flex_none()
                                .gap(px(2.))
                                .child(parts::group_label(name, p))
                                .children(rows)
                                .into_any_element(),
                        );
                    }
                }
                (first, groups)
            }
            Rail::Settings => {
                let groups = SettingsPage::GROUPS.iter().map(|(name, pages)| {
                    let rows = pages.iter().map(|&page| {
                        let row = SidebarRow::new(settings::page_icon(page), page.label(), page == place.settings);
                        self.row(format!("settings-{page:?}"), row, move |at| at.settings = page, p)
                    });
                    v_flex()
                        .flex_none()
                        .gap(px(2.))
                        .child(parts::group_label(*name, p))
                        .children(rows)
                        .into_any_element()
                });
                (Vec::new(), groups.collect())
            }
        }
    }

    /// The name at the top: the chosen project for the two icons that have one.
    fn title(&self, cx: &App) -> SharedString {
        let state = self.state.read(cx);
        let rail = state.place.section.rail();
        let project = || {
            state
                .current_project()
                .map(|project| SharedString::from(project.name.clone()))
        };
        match rail {
            Rail::Projects => project().unwrap_or_else(|| "All projects".into()),
            Rail::Repository => project().unwrap_or_else(|| rail.label().into()),
            Rail::Dashboard | Rail::Settings => rail.label().into(),
        }
    }

    /// The line at the foot: only while something happens or is wrong.
    fn status(&self, p: &Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let note = EngineNote::of(state)?;
        let lead = match note.lead {
            Lead::Busy => Spinner::new()
                .with_size(Size::Size(px(12.)))
                .color(p.dim)
                .into_any_element(),
            Lead::Bad => div().size(px(7.)).rounded_full().bg(p.bad).into_any_element(),
            Lead::Update => icons::dense::download().size(px(12.)).into_any_element(),
        };
        let start = (state.connection == Connection::Down && state.daemon_busy.is_none()).then(|| {
            let state = self.state.clone();
            let ink = p.accent_hover;
            div()
                .id("status-start")
                .flex_none()
                .cursor_pointer()
                .text_color(p.accent)
                .hover(move |s| s.text_size(theme::LABEL).text_color(ink))
                .child("Start")
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    state.update(cx, |s, cx| s.daemon_action(DaemonAction::Start, cx));
                })
        });
        let open = self.state.clone();
        let tip = note.text.clone();
        Some(
            h_flex()
                .id("sidebar-status")
                .flex_none()
                .pl(parts::status_inset())
                .pr(px(20.))
                .py(theme::MD)
                .gap(theme::SM)
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .child(h_flex().flex_none().w(px(12.)).justify_center().child(lead))
                .child(div().flex_1().min_w_0().truncate().child(note.text))
                .children(start)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .when_some(note.page, |s, page| {
                    s.cursor_pointer()
                        .on_click(move |_, _, cx| open.update(cx, |s, cx| s.select_settings(page, cx)))
                })
                .into_any_element(),
        )
    }
}

/// What stands before the words of an [`EngineNote`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lead {
    /// Something is being done, or the first answer is awaited.
    Busy,
    Bad,
    /// A newer version waits.
    Update,
}

/// What there is to say about the engine: the line at the sidebar's foot, and the words of the
/// rail's dot. Nothing while it runs and all is well.
#[derive(Debug, Clone, PartialEq)]
pub struct EngineNote {
    pub lead: Lead,
    pub text: SharedString,
    /// The page of Settings that puts it right.
    pub page: Option<SettingsPage>,
}

impl EngineNote {
    pub fn of(state: &AppState) -> Option<Self> {
        let error = state.status.as_ref().and_then(|s| s.settings_error.as_deref());
        Self::from(state.connection, state.daemon_busy, error, state.update.as_ref())
    }

    fn from(
        connection: Connection,
        busy: Option<DaemonAction>,
        settings_error: Option<&str>,
        update: Option<&UpdateCheck>,
    ) -> Option<Self> {
        let note = |lead, text: SharedString, page| Some(Self { lead, text, page });
        if let Some(action) = busy {
            return note(Lead::Busy, action.progress().into(), None);
        }
        match connection {
            Connection::Connecting => note(Lead::Busy, "Connecting…".into(), None),
            Connection::Down => note(Lead::Bad, "Argus is not running".into(), Some(SettingsPage::Proxy)),
            Connection::Up => {
                if let Some(error) = settings_error.filter(|e| !e.is_empty()) {
                    return note(Lead::Bad, error.to_string().into(), Some(SettingsPage::Proxy));
                }
                let update = update.filter(|u| u.available)?;
                let text = match &update.latest {
                    Some(latest) => format!("Update to {latest}"),
                    None => "Update available".into(),
                };
                note(Lead::Update, text.into(), Some(SettingsPage::Updates))
            }
        }
    }
}

/// Where a project is, and what it has.
fn project_tip(project: &Project) -> String {
    let mut facts = vec![style::tilde(&project.root)];
    let mut counts = vec![widgets::counted(project.sessions, "session")];
    for (n, word) in [(project.running, "running"), (project.waiting, "waiting")] {
        if n > 0 {
            counts.push(format!("{n} {word}"));
        }
    }
    if project.worktrees > 0 {
        counts.push(widgets::counted(project.worktrees, "worktree"));
    }
    facts.push(counts.join(" · "));
    facts.join("\n")
}

/// "2 live" behind Conversations: the sessions that run or wait. Nothing for none.
fn live_words(live: i64) -> Option<SharedString> {
    (live > 0).then(|| format!("{} live", widgets::n(live)).into())
}

/// Icon of a button of the rail. No two places share one: the folder is a project's, the
/// kanban square the board's, the pull request the reviews'.
pub fn rail_icon(rail: Rail) -> Icon {
    match rail {
        Rail::Projects => icons::folder_kanban(),
        Rail::Repository => icons::worktree(),
        Rail::Dashboard => icons::dashboard(),
        Rail::Settings => icons::settings(),
    }
}

fn part_icon(part: ProjectPart) -> Icon {
    match part {
        ProjectPart::Board => icons::kanban(),
        ProjectPart::Conversations => icons::messages(),
        ProjectPart::Reviews => icons::pull_request(),
    }
}

fn repo_icon(tab: RepoTab) -> Icon {
    match tab {
        RepoTab::Worktrees => icons::folder_tree(),
        RepoTab::Branches => icons::git_branch(),
        RepoTab::Changes => icons::file_diff(),
        RepoTab::Tables => icons::table(),
        RepoTab::Flame => icons::flame(),
    }
}

fn page_icon(page: Section) -> Icon {
    match page {
        Section::Overview => icons::chart(),
        Section::Sessions => icons::layers(),
        Section::Savings => icons::trending_down(),
        Section::Rules => icons::sliders(),
        Section::Cache => icons::database(),
        Section::Folders => icons::graph(),
        Section::Replay => icons::history(),
        _ => icons::note(),
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let rail = self.state.read(cx).place.section.rail();
        let (rows, groups) = self.rows(&p, cx);
        let title = self.title(cx);
        let menu = self.project_menu(cx);
        let none = self.state.read(cx).projects_sorted().is_empty();
        let note = (matches!(rail, Rail::Projects | Rail::Repository) && none)
            .then(|| self.no_projects(cx))
            .flatten()
            .map(|text| {
                div()
                    .px(px(16.))
                    .py(theme::SM)
                    .text_size(theme::CAPTION)
                    .text_color(p.dim)
                    .child(text)
            });
        let status = self.status(&p, cx);
        v_flex()
            .flex_none()
            .w(theme::SIDEBAR_WIDTH)
            .h_full()
            .bg(p.sidebar)
            .border_r_1()
            .border_color(p.sidebar_line)
            .text_color(p.sidebar_ink)
            // The shell draws the window's buttons over this strip.
            .child(parts::title_strip())
            .child(
                h_flex()
                    .flex_none()
                    .h(px(44.))
                    .pt(theme::XS)
                    .pb(theme::LG)
                    .pr(px(if menu.is_some() { parts::SIDEBAR_EDGE } else { 20. }))
                    .gap(theme::XS)
                    .child(parts::sidebar_title(title, window).flex_1().min_w_0())
                    .children(menu),
            )
            .when(!rows.is_empty(), |s| {
                s.child(
                    v_flex()
                        .flex_none()
                        .px(px(parts::SIDEBAR_EDGE))
                        .pb(theme::XS)
                        .gap(theme::XS)
                        .children(rows),
                )
            })
            .child(
                v_flex()
                    .id(SharedString::from(format!("sidebar-groups-{rail:?}")))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(parts::SIDEBAR_EDGE))
                    .pb(theme::LG)
                    .gap(theme::XS)
                    // Why no project is listed, over "New project".
                    .children(note)
                    .children(groups),
            )
            .children(status.map(|status| {
                div()
                    .flex_none()
                    .border_t_1()
                    .border_color(p.sidebar_line)
                    .child(status)
            }))
    }
}

impl Sidebar {
    /// Why no project is listed.
    fn no_projects(&self, cx: &App) -> Option<SharedString> {
        let state = self.state.read(cx);
        if !state.is_up() && !fixtures::enabled() {
            return None;
        }
        if state.projects_supported == Some(false) && !fixtures::enabled() {
            return Some(OLDER_ENGINE.into());
        }
        match (&state.projects, &state.projects_error) {
            (None, Some(error)) => Some(format!("The projects did not load: {error}").into()),
            (None, None) => None,
            (Some(_), _) => Some("Folders you open in Codex show up here.".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_engine_is_spoken_of_only_while_there_is_something_to_say() {
        let update = |available, latest: Option<&str>| UpdateCheck {
            available,
            latest: latest.map(str::to_string),
            ..UpdateCheck::default()
        };
        assert_eq!(EngineNote::from(Connection::Up, None, None, None), None);
        assert_eq!(
            EngineNote::from(Connection::Up, None, Some(""), Some(&update(false, None))),
            None
        );
        let down = EngineNote::from(Connection::Down, None, None, None).unwrap();
        assert_eq!((down.lead, down.page), (Lead::Bad, Some(SettingsPage::Proxy)));
        assert_eq!(down.text, "Argus is not running");
        // What is being done comes before what is wrong.
        let starting = EngineNote::from(Connection::Down, Some(DaemonAction::Start), None, None).unwrap();
        assert_eq!((starting.lead, starting.page), (Lead::Busy, None));
        let first = EngineNote::from(Connection::Connecting, None, None, None).unwrap();
        assert_eq!(first.lead, Lead::Busy);
        // An error of the settings comes before an update.
        let newer = update(true, Some("0.6.1"));
        let wrong = EngineNote::from(Connection::Up, None, Some("settings.json: line 3"), Some(&newer)).unwrap();
        assert_eq!((wrong.lead, wrong.page), (Lead::Bad, Some(SettingsPage::Proxy)));
        let waits = EngineNote::from(Connection::Up, None, None, Some(&newer)).unwrap();
        assert_eq!(live_words(0), None);
        assert_eq!(live_words(2).as_deref(), Some("2 live"));
        assert_eq!((waits.lead, waits.page), (Lead::Update, Some(SettingsPage::Updates)));
        assert_eq!(waits.text, "Update to 0.6.1");
        let unnamed = EngineNote::from(Connection::Up, None, None, Some(&update(true, None))).unwrap();
        assert_eq!(unnamed.text, "Update available");
    }
}
