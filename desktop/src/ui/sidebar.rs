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
//!  ⌄ Projects                 every project; a click chooses it and stays on the page
//!     ▦ All projects
//!     ▢ shop-mono   ●  24
//!     ▢ repo    client-a  7   two projects of one name: the folder above each, dim ([`told_apart`])
//!     ▢ repo    client-b  3
//!  + New project              a dialog: a folder becomes a project (`projects/manage.rs`)
//!  ⌄ Services                 only for a project that has services (a monorepo): a click narrows
//!     ▦ All services          its board and its sessions to one, a second click shows all again
//!     ◇ api             3     its open issues
//!     ⌄ Show all 20           at most eight are listed until this is clicked ([`listed_services`])
//!
//!  ● Argus is not running     only while there is something to say
//! ```
//!
//! | icon       | rows                                                    | groups                       |
//! |------------|---------------------------------------------------------|------------------------------|
//! | Projects   | Board, Conversations, Reviews | Projects, Services, Deleted folders |
//! | Repository | Worktrees, Branches, Changes, Tables, Flame graph       | Projects (without "All"), Deleted folders |
//! | Dashboard  | Dashboard                                               | Activity, Savings, Graph     |
//! | Workspaces | Chat, Branches, Repositories, People: of the chosen workspace, whose name and menu are over them | Workspaces: one row each, the requests to join with how each stands, "New workspace", "Join with a link" |
//! | Settings   | none                                                    | the three groups of its pages |
//!
//! The project is ONE for Projects and Repository ([`Place::project`]): choosing it under one icon
//! chooses it under the other. The workspace of Workspaces is a choice of its own
//! ([`Place::workspace`]). The projects come before the services: a project with many
//! services does not push the list of projects out of sight. Whether a group is folded is kept
//! in the preferences ([`Prefs::sidebar_folded`](crate::state::Prefs::sidebar_folded)).

use std::collections::{BTreeMap, HashMap};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::spinner::Spinner;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, IconName, Sizable as _, Size, h_flex, v_flex};

use super::board::BoardData;
use super::parts::{self, SidebarRow};
use super::projects::{fixtures, manage, service, style};
use super::reviewer::ReviewData;
use super::team::dialogs::{self, Ask};
use super::team::people_page::online_words;
use super::team::{TeamData, core_words, link_words, page as team_page, words as team_words};
use super::{icons, settings, widgets};
use crate::api::OLDER_ENGINE;
use crate::api::projects::Project;
use crate::api::team::{self, Workspace, WorkspaceRow};
use crate::cli::{DaemonAction, UpdateCheck};
use crate::state::{AppState, Connection, Place, ProjectPart, Rail, RepoTab, Section, SettingsPage, WorkspacePart};
use crate::theme::{self, Palette};

/// Groups that can be folded.
const PROJECTS: &str = "Projects";
const SERVICES: &str = "Services";
const GONE: &str = "Deleted folders";
const WORKSPACES: &str = "Workspaces";
/// The services that are listed until "Show all" is clicked.
const SERVICES_SHOWN: usize = 8;

/// The sidebar.
pub struct Sidebar {
    state: Entity<AppState>,
    /// For the open issues behind Board.
    board: Entity<BoardData>,
    /// For the number behind Reviews.
    reviews: Entity<ReviewData>,
    /// For the workspaces, and what stands behind the rows of the one that is open.
    team: Entity<TeamData>,
    /// The project whose services are all listed: "Show all" was clicked for it.
    all_services: Option<String>,
    _subscriptions: Vec<Subscription>,
}

impl Sidebar {
    pub fn new(
        state: Entity<AppState>,
        board: Entity<BoardData>,
        reviews: Entity<ReviewData>,
        team: Entity<TeamData>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&board, |_, _, cx| cx.notify()),
            cx.observe(&reviews, |_, _, cx| cx.notify()),
            cx.observe(&team, |_, _, cx| cx.notify()),
        ];
        Self {
            state,
            board,
            reviews,
            team,
            all_services: None,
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
        let open = !folded(&self.state.read(cx).prefs.sidebar_folded, name);
        let state = self.state.clone();
        // Remembered: the preferences keep it for the next start.
        let head = parts::group_header(SharedString::from(format!("group-{name}")), name, open, p).on_click(
            move |_, _, cx| {
                state.update(cx, |s, cx| {
                    s.update_prefs(
                        |prefs| {
                            prefs.sidebar_folded.insert(name.to_string(), open);
                        },
                        cx,
                    )
                })
            },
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
    /// the page. `count` is the number behind a name; `services` is the group of the chosen
    /// project's services, which stands between the two.
    fn project_groups(
        &self,
        with_all: bool,
        services: Option<AnyElement>,
        count: impl Fn(&Project) -> i64,
        p: &Palette,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let state = self.state.read(cx);
        let chosen = state.chosen_project();
        let (mut there, mut gone) = (Vec::new(), Vec::new());
        let projects = state.projects_sorted();
        let above = told_apart(&projects);
        for project in projects {
            let id: SharedString = project.id.clone().into();
            let dot = (project.running > 0 || project.waiting > 0).then(|| {
                style::dot(
                    SharedString::from(format!("sidebar-dot-{id}")),
                    state.project_dot(project).into(),
                    style::DOT,
                    p,
                )
            });
            // Another project has the same name: the folder above this one says which it is.
            // The whole path is in the tooltip of the row. Words that are too long are cut
            // where the projects of that name read the same, so that what differs stays.
            let above = above.get(&project.id).map(|(above, cut)| {
                div()
                    .flex_none()
                    .max_w(px(ABOVE_MOST))
                    .overflow_hidden()
                    .whitespace_nowrap()
                    .map(|words| match cut {
                        Cut::Front => words.text_ellipsis_start(),
                        Cut::End => words.text_ellipsis(),
                    })
                    .text_size(theme::CAPTION)
                    .text_color(p.dim)
                    .child(SharedString::from(above.clone()))
                    .into_any_element()
            });
            let mark = (above.is_some() || dot.is_some()).then(|| {
                h_flex()
                    .flex_none()
                    .gap(theme::ICON_GAP)
                    .children(above)
                    .children(dot)
                    .into_any_element()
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
        // The services of the chosen project stand under the projects, never over them.
        groups.extend(services);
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
        let count = project.services.len();
        let every = self.all_services.as_deref() == Some(project.id.as_str());
        let at = project.services.iter().position(|s| chosen == Some(s.path.as_str()));
        for ix in listed_services(count, at, every) {
            let (service, open) = (&project.services[ix], open[ix]);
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
        // A long list is cut: the projects under it stay in reach.
        if let Some(words) = more_words(count, every) {
            let icon = if every {
                Icon::new(IconName::ChevronUp)
            } else {
                icons::chevron_down()
            };
            let id = project.id.clone();
            let more = SidebarRow::new(icon, words, false)
                .sub()
                .build("sidebar-service-more", p)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.all_services = (!every).then(|| id.clone());
                    cx.notify();
                }))
                .into_any_element();
            rows.push(more);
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

    /// The four parts of the workspace that is shown.
    fn workspace_rows(&self, row: &WorkspaceRow, p: &Palette, cx: &Context<Self>) -> Vec<AnyElement> {
        let place = &self.state.read(cx).place;
        let data = self.team.read(cx);
        let held = data.workspace(&row.id);
        let unread = data.unread(row, cx);
        let online = data.online(row, cx);
        let named = data.names_me(row, cx);
        let fixes = held.is_some_and(|held| held.open_branches().any(|branch| branch.waits_for_me()));
        let branches = held.map_or(row.branches, |held| held.open_branches().count() as i64);
        WorkspacePart::ALL
            .into_iter()
            .map(|part| {
                let line = SidebarRow::new(
                    workspace_icon(part),
                    part.label(),
                    place.workspace_shown() == Some(part),
                );
                let line = match part {
                    // A dot for what was not read, a number for posts that name this person.
                    WorkspacePart::Chat => line
                        .mark((unread > 0).then(|| parts::dot(p.accent).flex_none().into_any_element()))
                        .count(named as i64),
                    WorkspacePart::Branches => line
                        .mark(fixes.then(|| parts::dot(p.warn).flex_none().into_any_element()))
                        .count(branches),
                    WorkspacePart::Repositories => {
                        let there = |held: &Workspace| held.repos.iter().filter(|repo| repo.is_there()).count();
                        line.mark(quiet_mark(repo_count(row, held.map_or(0, |held| there(held))), p))
                    }
                    WorkspacePart::People => line.mark(quiet_mark(Some(online_words(online).to_string()), p)),
                };
                let tip = part_tip(part, unread, held.map_or(0, |held| held.overlaps.len()), fixes);
                let app = self.state.clone();
                line.build(SharedString::from(format!("workspace-{}", part.key())), p)
                    .when_some(tip, |s, tip| {
                        s.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    })
                    .on_click(move |_, _, cx| app.update(cx, |s, cx| s.select_workspace_part(part, cx)))
                    .into_any_element()
            })
            .collect()
    }

    /// The Workspaces group: one row for each, the requests to join that wait for an admin, and
    /// the two ways to another workspace under it. Nothing before the engine said which there
    /// are, and with one that knows none.
    fn workspace_groups(&self, p: &Palette, cx: &Context<Self>) -> Vec<AnyElement> {
        let state = self.state.read(cx);
        let data = self.team.read(cx);
        let Some(link) = data.link.clone().filter(|_| !data.older) else {
            return Vec::new();
        };
        let shown = data.shown_row(cx).map(|row| row.id.clone());
        let mut rows: Vec<AnyElement> = Vec::new();
        for row in &link.workspaces {
            let id = row.id.clone();
            let waits: Vec<_> = data.joins_of(&id).cloned().collect();
            let joins = team_words::wants_to_join(&waits, waits.len() as i64);
            let agents = core_words::wants(data.core_asks_of(row), None);
            let asked: Vec<String> = joins.into_iter().chain(agents).collect();
            let unread = data.unread(row, cx);
            // Who waits for the user comes before what was said.
            let dot = match (!asked.is_empty(), unread > 0) {
                (true, _) => Some(p.warn),
                (false, true) => Some(p.accent),
                (false, false) => None,
            };
            let project = state.project(&row.project_id).map(|project| project.name.as_str());
            let tip = workspace_tip(row, project, asked, unread);
            let app = self.state.clone();
            let line = SidebarRow::new(icons::users(), row.name.clone(), shown.as_ref() == Some(&id))
                .sub()
                .mark(dot.map(|color| parts::dot(color).flex_none().into_any_element()))
                .build(SharedString::from(format!("sidebar-workspace-{id}")), p)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(move |_, _, cx| app.update(cx, |s, cx| s.choose_workspace(id.clone(), cx)))
                .into_any_element();
            rows.push(line);
        }
        // A request of this computer: it is in no workspace yet, so the row leads to the page
        // that says all of how it stands. What it is stands here too: nobody looks for the
        // reason behind a row that only waits.
        for joining in team_words::asked_to_join(&link.joining, &data.ended, widgets::unix_now()) {
            let (app, tip) = (self.state.clone(), link_words::stands(joining).1);
            let mark = match joining.can_stop {
                true => {
                    let (busy, data, id) = (data.is_busy(&joining.id), self.team.clone(), joining.id.clone());
                    Button::new(SharedString::from(format!("sidebar-joining-stop-{id}")))
                        .label("Stop")
                        .ghost()
                        .xsmall()
                        .rounded(theme::RADIUS_BUTTON)
                        .loading(busy)
                        .on_click(move |_, _, cx| {
                            // The row under it leads away.
                            cx.stop_propagation();
                            data.update(cx, |data, cx| data.stop_joining(&id, cx));
                        })
                        .into_any_element()
                }
                false => div()
                    .flex_none()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(match joining.state == team::state::WAITING {
                        true => "waiting",
                        false => "not in",
                    })
                    .into_any_element(),
            };
            let line = SidebarRow::new(icons::users(), team_words::joining_name(joining).to_string(), false)
                .sub()
                .mark(Some(mark))
                .note(link_words::in_short(joining))
                .build(SharedString::from(format!("sidebar-joining-{}", joining.id)), p)
                .text_color(p.dim)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .on_click(move |_, _, cx| app.update(cx, |s, cx| s.start_workspace(cx)))
                .into_any_element();
            rows.push(line);
        }
        let mut groups: Vec<AnyElement> = Vec::new();
        groups.extend(self.group(WORKSPACES, rows, p, cx));
        // The project the user works in, when it has no workspace: the form begins with it.
        let project = state.chosen_project().filter(|id| data.row_of(id).is_none()).cloned();
        let way = |id: &'static str, icon: Icon, label: &'static str, tip: &'static str, ask: Ask| {
            let data = self.team.clone();
            SidebarRow::new(icon, label, false)
                .build(id, p)
                .tooltip(move |window, cx| Tooltip::new(tip).build(window, cx))
                .on_click(move |_, window, cx| dialogs::open(ask.clone(), &data, window, cx))
                .into_any_element()
        };
        groups.push(way(
            "sidebar-workspace-new",
            icons::plus(),
            "New workspace",
            "Share a project with teammates",
            Ask::NewWorkspace { project },
        ));
        groups.push(way(
            "sidebar-workspace-join",
            icons::link(),
            "Join with a link",
            "Ask to be let into a teammate's workspace",
            Ask::Join,
        ));
        groups
    }

    /// The menu behind the name of the workspace that is shown.
    fn workspace_menu(&self, p: &Palette, cx: &App) -> Option<AnyElement> {
        if self.state.read(cx).place.section.rail() != Rail::Workspaces {
            return None;
        }
        let row = self.team.read(cx).shown_row(cx)?.clone();
        Some(team_page::workspace_menu(
            "sidebar-workspace-menu",
            &self.team,
            &row,
            p,
            cx,
        ))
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
                let rows: Vec<AnyElement> = rows.into();
                let services = self.services(p, cx);
                let groups = self.project_groups(true, services, |project| project.sessions, p, cx);
                (rows, groups)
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
                    self.project_groups(false, None, |project| project.worktrees, p, cx),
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
            Rail::Workspaces => {
                let shown = self.team.read(cx).shown_row(cx);
                let rows = shown.map(|row| self.workspace_rows(row, p, cx)).unwrap_or_default();
                (rows, self.workspace_groups(p, cx))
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

    /// The name at the top: the chosen project for the two icons that have one, the workspace
    /// that is shown for theirs.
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
            Rail::Workspaces => match self.team.read(cx).shown_row(cx) {
                Some(row) if !row.name.trim().is_empty() => row.name.clone().into(),
                _ => rail.label().into(),
            },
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
            Lead::Bad => parts::dot(p.bad).into_any_element(),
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

/// The widest the folder above a project is drawn; the rest is cut.
const ABOVE_MOST: f32 = 84.;

/// Whether the group `name` is folded: as the preferences say, and without a word of theirs
/// only the deleted folders are.
fn folded(kept: &BTreeMap<String, bool>, name: &str) -> bool {
    kept.get(name).copied().unwrap_or(name == GONE)
}

/// Where words that do not fit are cut.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cut {
    /// At their front: their end stays.
    Front,
    /// At their end: their front stays.
    End,
}

/// How many letters of a word that is cut surely stay in sight ([`ABOVE_MOST`] wide).
const CUT_SHOWS: usize = 10;

/// Where the words that tell projects of one name apart are cut when they do not fit: where
/// what stays in sight differs. Of each word about the first and the last [`CUT_SHOWS`] letters
/// are looked at. The end is cut only when every word then begins in its own way and two of
/// them end alike ("alpha-customer-project", "beta-customer-project"). In every other case the
/// front is cut: words that begin alike ("customer-project-alpha", "customer-project-beta",
/// also beside a third that begins in another way) keep the end that differs, and when nothing
/// says more the folder nearest to the project stands last.
fn cut_for(words: &[String]) -> Cut {
    // What stays in sight of every word under one cut is different for each of them.
    let differ = |seen: &dyn Fn(&String) -> String| -> bool {
        let mut seen: Vec<String> = words.iter().map(seen).collect();
        seen.sort();
        seen.windows(2).all(|pair| pair[0] != pair[1])
    };
    let front = |word: &String| -> String { word.chars().take(CUT_SHOWS).collect() };
    let end = |word: &String| -> String {
        let letters: Vec<char> = word.chars().collect();
        letters[letters.len().saturating_sub(CUT_SHOWS)..].iter().collect()
    };
    if differ(&front) && !differ(&end) {
        Cut::End
    } else {
        Cut::Front
    }
}

/// What tells projects of one name apart, by the id of the project: the words, and where they
/// are cut when they do not fit ([`cut_for`]). The words are the folders above its own, as few
/// as it takes ("client-a", or "work/client-a" when that folder has a twin too). Projects of
/// one name in one folder (two neighbours the user gave the same name) are told apart by their
/// own folders instead ("api", "web"). A project whose name no other has is not in it.
fn told_apart(projects: &[&Project]) -> HashMap<String, (String, Cut)> {
    let folders = |project: &Project| -> Vec<String> {
        let parts = project.root.split('/').filter(|part| !part.is_empty());
        parts.map(str::to_string).collect()
    };
    let last = |parts: &[String], depth: usize| parts[parts.len().saturating_sub(depth)..].join("/");
    // The fewest of the last folders that give every one of them words of its own.
    let fewest = |paths: &[Vec<String>]| -> Option<usize> {
        let deepest = paths.iter().map(Vec::len).max().unwrap_or(0);
        (1..=deepest).find(|&depth| {
            let mut words: Vec<String> = paths.iter().map(|parts| last(parts, depth)).collect();
            words.sort();
            words.windows(2).all(|pair| pair[0] != pair[1])
        })
    };
    let mut by_name: HashMap<&str, Vec<&Project>> = HashMap::new();
    for project in projects {
        by_name.entry(project.name.as_str()).or_default().push(project);
    }
    let mut told = HashMap::new();
    for same in by_name.into_values().filter(|same| same.len() > 1) {
        let whole: Vec<Vec<String>> = same.iter().map(|project| folders(project)).collect();
        let above: Vec<Vec<String>> = whole
            .iter()
            .map(|parts| parts[..parts.len().saturating_sub(1)].to_vec())
            .collect();
        let deepest = above.iter().map(Vec::len).max().unwrap_or(0);
        let words: Vec<String> = match fewest(&above) {
            Some(depth) => above.iter().map(|parts| last(parts, depth)).collect(),
            // The folders above say the same for two of them. Their own folders tell them
            // apart, when every one has a folder; else all the folders above (the same folder
            // twice: nothing tells it from itself).
            None => match fewest(&whole).filter(|_| whole.iter().all(|parts| !parts.is_empty())) {
                Some(depth) => whole.iter().map(|parts| last(parts, depth)).collect(),
                None => above.iter().map(|parts| last(parts, deepest)).collect(),
            },
        };
        let cut = cut_for(&words);
        for (project, words) in same.iter().zip(words) {
            if !words.is_empty() {
                told.insert(project.id.clone(), (words, cut));
            }
        }
    }
    told
}

/// The services that are listed, by their place: all of them when there are few or "Show all"
/// was clicked; else the first [`SERVICES_SHOWN`], with the chosen one in the last place when it
/// stands further down, so that what narrows the board is always in sight.
fn listed_services(count: usize, chosen: Option<usize>, all: bool) -> Vec<usize> {
    if all || count <= SERVICES_SHOWN {
        return (0..count).collect();
    }
    let mut listed: Vec<usize> = (0..SERVICES_SHOWN).collect();
    if let Some(chosen) = chosen.filter(|&at| at >= SERVICES_SHOWN && at < count) {
        listed[SERVICES_SHOWN - 1] = chosen;
    }
    listed
}

/// The row under a long list of services: "Show all 20", or "Show fewer" once all are listed.
/// Nothing for a list that is short anyway.
fn more_words(count: usize, all: bool) -> Option<String> {
    (count > SERVICES_SHOWN).then(|| {
        if all {
            "Show fewer".to_string()
        } else {
            format!("Show all {}", widgets::n(count as i64))
        }
    })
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
        Rail::Workspaces => icons::users(),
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

fn workspace_icon(part: WorkspacePart) -> Icon {
    match part {
        WorkspacePart::Chat => icons::messages(),
        WorkspacePart::Branches => icons::git_branch(),
        WorkspacePart::Repositories => icons::folder_tree(),
        WorkspacePart::People => icons::users(),
    }
}

/// How many repositories a workspace has, and how many of them are connected on this computer
/// while one is missing: "3", "2 of 3". `there`: those on the computer of a member. The agent
/// works on them there, and none of them is missing here.
fn repo_count(row: &WorkspaceRow, there: usize) -> Option<String> {
    let all = row.repos.len();
    match row.connected() {
        _ if all == 0 => None,
        here if here + there < all => Some(format!("{here} of {all}")),
        _ => Some(all.to_string()),
    }
}

/// Small words behind the label of a row.
fn quiet_mark(words: Option<String>, p: &Palette) -> Option<AnyElement> {
    let mark = |words: String| {
        div()
            .flex_none()
            .text_size(theme::LABEL)
            .text_color(p.dim)
            .font_features(theme::tabular())
            .child(words)
            .into_any_element()
    };
    words.map(mark)
}

/// What the dot or the number of a part of a workspace stands for, when that is not plain.
fn part_tip(part: WorkspacePart, unread: usize, overlaps: usize, fixes: bool) -> Option<String> {
    match part {
        WorkspacePart::Chat => match unread {
            0 => None,
            1 => Some("1 post you did not read".into()),
            n => Some(format!("{n} posts you did not read")),
        },
        WorkspacePart::Branches if fixes => Some("Changes of yours do not fit with what others sent".into()),
        WorkspacePart::Branches => match overlaps {
            0 => None,
            1 => Some("1 file is changed by two members at once".into()),
            n => Some(format!("{n} files are changed by two members at once")),
        },
        WorkspacePart::Repositories | WorkspacePart::People => None,
    }
}

/// What the row of a workspace says to somebody who points at it: its whole name with the project
/// it is about on this computer, which tells two workspaces of one name apart, and what its dot
/// stands for. `asked`: who wants to join, and whose agent wants to work on this
/// computer.
fn workspace_tip(row: &WorkspaceRow, project: Option<&str>, asked: Vec<String>, unread: usize) -> String {
    let name = match project.filter(|project| *project != row.name) {
        Some(project) => format!("{} · {project}", row.name),
        None => row.name.clone(),
    };
    let unread = part_tip(WorkspacePart::Chat, unread, 0, false);
    let lines = std::iter::once(name).chain(asked).chain(unread);
    lines.collect::<Vec<_>>().join("\n")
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
        let menu = self.project_menu(cx).or_else(|| self.workspace_menu(&p, cx));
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
            // The shell draws the window's buttons over this strip. It ends on a line, as the
            // strip of the content beside it does, so the two lines meet.
            .child(parts::title_strip().border_b_1().border_color(p.sidebar_line))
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

    fn project(id: &str, name: &str, root: &str) -> Project {
        Project {
            id: id.into(),
            name: name.into(),
            root: root.into(),
            ..Default::default()
        }
    }

    /// The words of [`told_apart`] alone, by the id of the project.
    fn words_of(projects: &[Project]) -> HashMap<String, String> {
        let told = told_apart(&projects.iter().collect::<Vec<_>>());
        told.into_iter().map(|(id, (words, _))| (id, words)).collect()
    }

    #[test]
    fn projects_of_one_name_in_one_folder_are_told_apart_by_their_own_folders() {
        // Two neighbours the user gave one name: the folder above says the same for both.
        let named = [project("a", "Shop", "/work/api"), project("b", "Shop", "/work/web")];
        let told = words_of(&named);
        assert_eq!((told["a"].as_str(), told["b"].as_str()), ("api", "web"));
        // A third one of that name whose own folder has a twin: as many folders as it takes.
        let three = [
            project("a", "Shop", "/work/api"),
            project("b", "Shop", "/work/web"),
            project("c", "Shop", "/srv/web"),
        ];
        let told = words_of(&three);
        assert_eq!(
            (told["a"].as_str(), told["b"].as_str(), told["c"].as_str()),
            ("work/api", "work/web", "srv/web")
        );
        // Folders at the top of the disk have nothing above them.
        let top = [project("a", "Shop", "/api"), project("b", "Shop", "/web")];
        let told = words_of(&top);
        assert_eq!((told["a"].as_str(), told["b"].as_str()), ("api", "web"));
        // The folders above differ: they are the words, as before.
        let apart = [
            project("a", "repo", "/work/client-a/repo"),
            project("b", "repo", "/work/client-b/repo"),
        ];
        let told = words_of(&apart);
        assert_eq!((told["a"].as_str(), told["b"].as_str()), ("client-a", "client-b"));
    }

    #[test]
    fn words_that_do_not_fit_are_cut_where_they_read_the_same() {
        let words = |all: &[&str]| -> Vec<String> { all.iter().map(|word| word.to_string()).collect() };
        // They begin alike: the front is cut, the end that differs stays.
        assert_eq!(
            cut_for(&words(&["customer-project-alpha", "customer-project-beta"])),
            Cut::Front
        );
        // They only end alike: the end is cut.
        assert_eq!(
            cut_for(&words(&["alpha-customer-project", "beta-customer-project"])),
            Cut::End
        );
        // Nothing says more: the end stays, where the folder nearest to the project stands.
        assert_eq!(cut_for(&words(&["api", "web"])), Cut::Front);
        assert_eq!(cut_for(&words(&["work", "work"])), Cut::Front);
        assert_eq!(cut_for(&words(&[])), Cut::Front);
        // Three of one name, two of them begin alike and all three end with the same letter:
        // the front is cut, or the two long ones would read the same.
        assert_eq!(
            cut_for(&words(&[
                "customer-project-alpha",
                "customer-project-beta",
                "other-data"
            ])),
            Cut::Front
        );
        let three = [
            project("a", "app", "/src/customer-project-alpha/app"),
            project("b", "app", "/src/customer-project-beta/app"),
            project("c", "app", "/src/other-data/app"),
        ];
        let told = told_apart(&three.iter().collect::<Vec<_>>());
        assert_eq!(told["a"], ("customer-project-alpha".to_string(), Cut::Front));
        assert_eq!(told["b"], ("customer-project-beta".to_string(), Cut::Front));
        assert_eq!(told["c"], ("other-data".to_string(), Cut::Front));
        // Three that begin each in its own way, two of them end alike: the end is cut.
        assert_eq!(
            cut_for(&words(&[
                "alpha-customer-project",
                "beta-customer-project",
                "other-data"
            ])),
            Cut::End
        );
        // Two that begin each in its own way and end alike for as far as can be seen.
        assert_eq!(cut_for(&words(&["alpha-dashboard", "omega-dashboard"])), Cut::End);
        // The cut is the same for all of one name, and is given with the words.
        let long = [
            project("a", "app", "/src/customer-project-alpha/app"),
            project("b", "app", "/src/customer-project-beta/app"),
            project("c", "other", "/src/other"),
        ];
        let told = told_apart(&long.iter().collect::<Vec<_>>());
        assert_eq!(told["a"], ("customer-project-alpha".to_string(), Cut::Front));
        assert_eq!(told["b"], ("customer-project-beta".to_string(), Cut::Front));
        assert!(!told.contains_key("c"));
    }

    #[test]
    fn projects_of_one_name_are_told_apart_by_the_folder_above_them() {
        let all = [
            project("a", "repo", "/work/client-a/repo"),
            project("b", "repo", "/work/client-b/repo"),
            project("c", "repo", "/home/tools/repo/"),
            project("d", "shop-mono", "/work/client-a/shop-mono"),
        ];
        let told = words_of(&all);
        let of = |id: &str| told.get(id).map(String::as_str);
        assert_eq!(
            (of("a"), of("b"), of("c")),
            (Some("client-a"), Some("client-b"), Some("tools"))
        );
        assert_eq!(of("d"), None, "no other project has its name");

        // The folder above has a twin too: one more folder, for all of that name.
        let deep = [
            project("a", "repo", "/work/one/app/repo"),
            project("b", "repo", "/work/two/app/repo"),
            project("c", "repo", "/work/three/web/repo"),
        ];
        let told = words_of(&deep);
        assert_eq!(told["a"], "one/app");
        assert_eq!(told["b"], "two/app");
        assert_eq!(told["c"], "three/web");

        // A name the user gave twice: the folders above still differ.
        let named = [project("a", "Shop", "/work/api"), project("b", "Shop", "/srv/web")];
        let told = words_of(&named);
        assert_eq!((told["a"].as_str(), told["b"].as_str()), ("work", "srv"));

        // Nothing tells the same folder from itself, and a project without a folder has no words.
        let same = [project("a", "repo", "/work/repo"), project("b", "repo", "/work/repo")];
        let told = words_of(&same);
        assert_eq!((told["a"].as_str(), told["b"].as_str()), ("work", "work"));
        let bare = [project("a", "repo", ""), project("b", "repo", "/repo")];
        assert!(told_apart(&bare.iter().collect::<Vec<_>>()).is_empty());
        assert!(told_apart(&[]).is_empty());
    }

    #[test]
    fn a_long_list_of_services_is_cut_and_keeps_the_chosen_one_in_sight() {
        let first: Vec<usize> = (0..SERVICES_SHOWN).collect();
        assert_eq!(listed_services(3, None, false), [0, 1, 2]);
        assert_eq!(listed_services(SERVICES_SHOWN, None, false), first);
        assert_eq!(listed_services(20, None, false), first);
        assert_eq!(
            listed_services(20, Some(2), false),
            first,
            "it is among the first anyway"
        );
        assert_eq!(listed_services(20, Some(15), false), [0, 1, 2, 3, 4, 5, 6, 15]);
        assert_eq!(listed_services(20, Some(99), false), first, "a service that is gone");
        assert_eq!(listed_services(20, Some(15), true), (0..20).collect::<Vec<_>>());
        assert_eq!(listed_services(0, None, false), Vec::<usize>::new());

        assert_eq!(more_words(SERVICES_SHOWN, false), None);
        assert_eq!(more_words(20, false).as_deref(), Some("Show all 20"));
        assert_eq!(more_words(20, true).as_deref(), Some("Show fewer"));
    }

    #[test]
    fn the_row_of_the_repositories_says_how_many_are_not_connected_here() {
        use crate::api::workspace::RepoRow;
        let row = |projects: &[Option<&str>]| WorkspaceRow {
            repos: projects
                .iter()
                .map(|project| RepoRow {
                    project_id: project.map(str::to_string),
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        assert_eq!(repo_count(&row(&[]), 0), None, "an engine that says nothing of them");
        assert_eq!(
            repo_count(&row(&[Some("a"), Some("b"), None]), 0).as_deref(),
            Some("2 of 3")
        );
        assert_eq!(repo_count(&row(&[Some("a"), Some("b")]), 0).as_deref(), Some("2"));
        // What is at a member is not missing here.
        assert_eq!(repo_count(&row(&[None, None]), 2).as_deref(), Some("2"));
        assert_eq!(repo_count(&row(&[Some("a"), None, None]), 1).as_deref(), Some("1 of 3"));
    }

    #[test]
    fn a_dot_and_a_number_of_a_workspace_are_told_in_words() {
        use WorkspacePart::*;
        assert_eq!(part_tip(Chat, 0, 3, false), None);
        assert_eq!(part_tip(Chat, 1, 0, false).as_deref(), Some("1 post you did not read"));
        assert_eq!(
            part_tip(Chat, 12, 0, false).as_deref(),
            Some("12 posts you did not read")
        );
        assert_eq!(part_tip(Branches, 4, 0, false), None);
        assert_eq!(
            part_tip(Branches, 0, 1, false).as_deref(),
            Some("1 file is changed by two members at once")
        );
        assert_eq!(
            part_tip(Branches, 0, 2, false).as_deref(),
            Some("2 files are changed by two members at once")
        );
        assert_eq!(
            (part_tip(Repositories, 1, 1, false), part_tip(People, 1, 1, false)),
            (None, None)
        );
    }

    #[test]
    fn a_workspace_is_named_with_its_project_and_with_what_its_dot_means() {
        let row = WorkspaceRow {
            name: "cart-demo".into(),
            ..Default::default()
        };
        assert_eq!(workspace_tip(&row, None, Vec::new(), 0), "cart-demo");
        assert_eq!(workspace_tip(&row, Some("cart-demo"), Vec::new(), 0), "cart-demo");
        assert_eq!(
            workspace_tip(&row, Some("shop-mono"), Vec::new(), 0),
            "cart-demo · shop-mono"
        );
        let asked = vec![
            "Tomo wants to join cart-demo".to_string(),
            "Saraa's agent wants to work on this computer".to_string(),
        ];
        assert_eq!(
            workspace_tip(&row, Some("shop-mono"), asked, 2),
            "cart-demo · shop-mono\nTomo wants to join cart-demo\nSaraa's agent wants to work on this computer\n2 posts you did not \
             read"
        );
    }

    #[test]
    fn a_group_is_folded_as_the_preferences_say() {
        let mut kept = BTreeMap::new();
        // A file from before 0.7.0 says nothing: only the deleted folders are folded.
        assert!(!folded(&kept, PROJECTS) && !folded(&kept, SERVICES));
        assert!(folded(&kept, GONE));
        kept.insert(SERVICES.to_string(), true);
        kept.insert(GONE.to_string(), false);
        assert!(folded(&kept, SERVICES) && !folded(&kept, GONE) && !folded(&kept, PROJECTS));
    }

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
