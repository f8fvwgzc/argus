//! The head of a project, over its list and its page (DESIGN.md section 2): which project, and
//! what of it. The sidebar chooses WHERE, the tabs here choose WHAT; the two never repeat each
//! other.
//!
//! ```text
//!  shop / web / apps/admin   ● running                              Invite   ···
//!  Issues 9   Chats   Reviews     Changes   Branches   Worktrees   Database   Flame graph     Team ●
//!  ──────────────────────────────────────────────────────────────────────────────────────────────────────────
//! ```
//!
//! The tabs stand in three groups: what belongs to the project, what its repositories have, and
//! the people. All projects together have only the first one. The page of an issue has no head
//! ([`Place::has_project_head`]): it says itself where it belongs and has all of the height.

use std::path::PathBuf;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, ClipboardItem, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription,
    Window, div, px,
};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::{h_flex, v_flex};

use super::{manage, style};
use crate::api::projects::{Project, session_status};
use crate::api::team::WorkspaceRow;
use crate::state::{AppState, Place, ProjectPart, RepoTab, Section, WorkspacePart};
use crate::theme::{self, Palette};
use crate::ui::board::BoardData;
use crate::ui::team::TeamData;
use crate::ui::team::dialogs::{self, Ask};
use crate::ui::{icons, parts, widgets};

/// Height of the whole head: the row with the name and the row of tabs, with the line under it.
pub fn height() -> f32 {
    2. * f32::from(theme::TITLEBAR) + 1.
}

/// From one tab to the next in a group, and from one group to the next: in a window with room,
/// and in a narrow one ([`gaps`]).
const ROOMY: (Pixels, Pixels) = (px(20.), px(40.));
const TIGHT: (Pixels, Pixels) = (px(12.), px(24.));
/// The width the tabs need with the wider gaps.
const ROOM: f32 = 880.;

/// One tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Part(ProjectPart),
    Repo(RepoTab),
}

impl View {
    /// What the place shows.
    fn of(place: &Place) -> Self {
        match place.section {
            Section::Repository => Self::Repo(place.repo_tab),
            _ => Self::Part(place.part),
        }
    }

    fn label(self) -> &'static str {
        match self {
            Self::Part(part) => part.label(),
            Self::Repo(tab) => tab.label(),
        }
    }

    fn key(self) -> &'static str {
        match self {
            Self::Part(part) => part.key(),
            Self::Repo(tab) => tab.key(),
        }
    }

    fn show(self, place: &mut Place) {
        match self {
            Self::Part(part) => place.show_part_from_tab(part),
            Self::Repo(tab) => place.show_repo(tab),
        }
    }
}

/// The tabs of a project, in groups. `repository`: the one whose pages are shown. A folder without
/// any repository has no branches and no changes; the one of them that is shown all the same
/// keeps its tab, and its page says why it is empty.
fn views(project: Option<&Project>, repository: Option<&Project>, now: View) -> Vec<Vec<View>> {
    use ProjectPart::{Board, Conversations, Reviews, Team};
    let own = vec![View::Part(Board), View::Part(Conversations), View::Part(Reviews)];
    if project.is_none() {
        return vec![own];
    }
    let git = repository.is_some_and(Project::is_repository);
    let of_git = RepoTab::ALL
        .into_iter()
        .filter(|tab| git || tab.is_wide() || now == View::Repo(*tab));
    vec![own, of_git.map(View::Repo).collect(), vec![View::Part(Team)]]
}

/// The gaps of the tabs for a head this wide.
fn gaps(width: f32) -> (Pixels, Pixels) {
    if width >= ROOM { ROOMY } else { TIGHT }
}

/// What stands behind the name of a tab.
#[derive(Debug, Clone, PartialEq)]
enum Behind {
    Nothing,
    Count(i64),
    /// Something is new; `true`: it waits for the user.
    Dot(bool),
}

/// A number behind a tab; nothing for zero.
fn count(n: i64) -> Behind {
    if n > 0 { Behind::Count(n) } else { Behind::Nothing }
}

/// The head.
pub struct ProjectHead {
    state: Entity<AppState>,
    board: Entity<BoardData>,
    team: Entity<TeamData>,
    _subscriptions: Vec<Subscription>,
}

impl ProjectHead {
    pub fn new(
        state: Entity<AppState>,
        board: Entity<BoardData>,
        team: Entity<TeamData>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&board, |_, _, cx| cx.notify()),
            cx.observe(&team, |_, _, cx| cx.notify()),
        ];
        Self {
            state,
            board,
            team,
            _subscriptions: subscriptions,
        }
    }

    /// Project / repository / service. Each but the last one leads back to itself.
    fn crumbs(&self, p: &Palette, cx: &App) -> AnyElement {
        let state = self.state.read(cx);
        let place = &state.place;
        let project = state.current_project();
        let repository = state.chosen_repository();
        let mut names: Vec<(SharedString, Option<SharedString>)> = Vec::new();
        names.push(match project {
            Some(project) => (project.name.clone().into(), None),
            None => ("All projects".into(), None),
        });
        names.extend(repository.map(|one| (one.name.clone().into(), Some(one.id.clone().into()))));
        if let (Some(project), Some(path)) = (project, place.service.as_deref()) {
            let of = repository.unwrap_or(project);
            let held = repository.map(|one| one.id.clone().into());
            names.push((of.service_name(path).to_string().into(), held));
        }
        let last = names.len() - 1;
        let (ink, dim) = (p.ink, p.dim);
        let id = project.map(|project| SharedString::from(project.id.clone()));
        let crumbs = names.into_iter().enumerate().flat_map(|(at, (name, held))| {
            let slash = (at > 0).then(|| div().flex_none().text_color(dim).child("/").into_any_element());
            let words = div().min_w_0().truncate().child(name);
            let crumb = match at == last {
                true => words
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ink)
                    .into_any_element(),
                false => {
                    let (app, id) = (self.state.clone(), id.clone());
                    words
                        .id(("project-crumb", at))
                        .text_color(dim)
                        .cursor_pointer()
                        .hover(move |s| s.text_color(ink))
                        .on_click(move |_, _, cx| {
                            app.update(cx, |s, cx| s.choose(id.clone(), held.clone(), None, cx));
                        })
                        .into_any_element()
                }
            };
            [slash, Some(crumb)].into_iter().flatten()
        });
        h_flex()
            .min_w_0()
            .gap(theme::SM)
            .text_size(theme::BODY)
            .children(crumbs)
            .into_any_element()
    }

    /// What stands behind a tab: how many open issues what the sidebar has chosen has, and a dot
    /// while something in the workspace is new or waits. The other tabs have no number.
    fn behind(&self, view: View, cx: &App) -> Behind {
        let state = self.state.read(cx);
        let scope = state.scope();
        match view {
            View::Part(ProjectPart::Board) => count(scope.open_issues(self.board.read(cx).issues()) as i64),
            View::Part(ProjectPart::Team) => {
                let team = self.team.read(cx);
                let Some(row) = state.current_project().and_then(|project| team.row_for(project)) else {
                    return Behind::Nothing;
                };
                match (team.joins_of(&row.id).next().is_some(), team.unread(row, cx) > 0) {
                    (true, _) => Behind::Dot(true),
                    (false, true) => Behind::Dot(false),
                    (false, false) => Behind::Nothing,
                }
            }
            View::Part(ProjectPart::Conversations | ProjectPart::Reviews) | View::Repo(_) => Behind::Nothing,
        }
    }

    fn tab(&self, view: View, on: bool, p: &Palette, cx: &App) -> AnyElement {
        let (ink, state) = (p.ink, self.state.clone());
        let small = |words: SharedString| {
            div()
                .flex_none()
                .text_size(theme::LABEL)
                .font_weight(FontWeight::NORMAL)
                .text_color(p.dim)
                .font_features(theme::tabular())
                .child(words)
                .into_any_element()
        };
        let behind = match self.behind(view, cx) {
            Behind::Nothing => None,
            Behind::Count(n) => Some(small(widgets::n(n).into())),
            Behind::Dot(waits) => {
                let color = if waits { p.warn } else { p.accent };
                Some(parts::dot(color).flex_none().into_any_element())
            }
        };
        h_flex()
            .id(SharedString::from(format!("project-tab-{}", view.key())))
            .relative()
            .flex_none()
            .h_full()
            .gap(theme::ICON_GAP)
            .text_size(theme::MESSAGE)
            .cursor_pointer()
            .when(on, |s| s.text_color(p.ink).font_weight(FontWeight::MEDIUM))
            .when(!on, |s| s.text_color(p.dim).hover(move |s| s.text_color(ink)))
            .child(view.label())
            .children(behind)
            // The line under the chosen one lies on the line of the head.
            .when(on, |s| {
                s.child(div().absolute().bottom(px(-1.)).left_0().right_0().h(px(2.)).bg(p.ink))
            })
            .on_click(move |_, _, cx| state.update(cx, |s, cx| s.go(|place| view.show(place), cx)))
            .into_any_element()
    }

    fn tabs(&self, window: &Window, p: &Palette, cx: &App) -> AnyElement {
        let state = self.state.read(cx);
        let now = View::of(&state.place);
        let groups = views(state.current_project(), state.current_repository(), now);
        let width = window.viewport_size().width - parts::sidebar_width(cx);
        let (tab, group) = gaps(f32::from(width));
        let groups = groups.into_iter().map(|views| {
            let tabs = views.into_iter().map(|view| self.tab(view, view == now, p, cx));
            h_flex().flex_none().h_full().gap(tab).children(tabs)
        });
        h_flex()
            .id("project-tabs")
            .w_full()
            .flex_none()
            .h(theme::TITLEBAR)
            .px(parts::PAGE_INSET)
            .gap(group)
            .overflow_x_scroll()
            .children(groups)
            .into_any_element()
    }

    /// The button that brings people to the project ([`way_to_invite`]). The page of the team has
    /// its own.
    fn invite(&self, project: &Project, cx: &App) -> Option<AnyElement> {
        if self.state.read(cx).place.is_team() {
            return None;
        }
        let way = way_to_invite(&self.state, &self.team, project, cx)?;
        let (app, data) = (self.state.clone(), self.team.clone());
        let button = parts::head_button("project-invite")
            .label("Invite")
            .icon(parts::head_icon(icons::user_plus()))
            .tooltip("Work on this project with teammates")
            .on_click(move |_, window, cx| way.go(&app, &data, window, cx));
        Some(button.into_any_element())
    }
}

/// How people are brought to a project.
#[derive(Debug, Clone, PartialEq)]
enum Way {
    /// A dialog: the link of its workspace, or the form for one.
    Ask(Ask),
    /// Its tab Team. The link of this computer is off, so the engine was not asked yet whether the
    /// project has a workspace: the tab asks, and has the buttons for every case.
    Tab,
}

impl Way {
    fn go(&self, state: &Entity<AppState>, team: &Entity<TeamData>, window: &mut Window, cx: &mut App) {
        match self {
            Way::Ask(ask) => dialogs::open(ask.clone(), team, window, cx),
            Way::Tab => state.update(cx, |s, cx| s.select_part(ProjectPart::Team, cx)),
        }
    }
}

/// The way to bring people to a project; `None`: the engine knows no workspaces or is not there,
/// or this member may not invite.
fn way_to_invite(state: &Entity<AppState>, team: &Entity<TeamData>, project: &Project, cx: &App) -> Option<Way> {
    // A folder is opened as a project first.
    if !project.is_open() {
        return None;
    }
    let team = team.read(cx);
    if team.link.is_some() {
        return ask_to_invite(team.row_for(project), project).map(Way::Ask);
    }
    let status = state.read(cx).status.as_ref()?.team.as_ref()?;
    // A link that is on is asked for, and is here in a moment.
    (!team.older && !status.on).then_some(Way::Tab)
}

/// What "Invite" opens: the link of the project's workspace for the one who may pass it on, the
/// form for a new workspace when it has none. A member who is no admin invites nobody.
fn ask_to_invite(row: Option<&WorkspaceRow>, project: &Project) -> Option<Ask> {
    match row {
        Some(row) if row.can_invite() => Some(Ask::Invite {
            workspace: row.id.clone(),
        }),
        Some(_) => None,
        None => Some(Ask::NewWorkspace {
            project: Some(project.id.clone().into()),
        }),
    }
}

impl Render for ProjectHead {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let state = self.state.read(cx);
        let project = state.current_project().cloned();
        let shown = state.asked_project().cloned();
        let state_word = shown.and_then(|project| {
            let word = |status| Some(style::status_word("project-state", status, &p));
            match (project.running > 0, project.waiting > 0) {
                (true, _) => word(session_status::RUNNING),
                (false, true) => word(session_status::WAITING),
                (false, false) => None,
            }
        });
        let invite = project.as_ref().and_then(|project| self.invite(project, cx));
        let keep = project
            .as_ref()
            .filter(|project| !project.is_open() && !project.missing);
        let keep = keep.map(|project| {
            let (app, root) = (self.state.clone(), project.root.clone());
            parts::head_button("project-open")
                .label("Open as a project")
                .icon(parts::head_icon(icons::plus()))
                .tooltip("Keep this folder in the list of projects")
                .on_click(move |_, _, cx| manage::open_at(&app, root.clone(), cx))
                .into_any_element()
        });
        let menu = project.map(|project| project_menu("project-menu", &self.state, &self.team, &project, cx));
        v_flex()
            .w_full()
            .flex_none()
            .bg(p.window)
            .border_b_1()
            .border_color(p.hairline)
            .child(
                parts::project_strip(&p)
                    .child(self.crumbs(&p, cx))
                    .children(state_word)
                    .child(div().flex_1())
                    .children(keep)
                    .children(invite)
                    .children(menu),
            )
            .child(self.tabs(window, &p, cx))
    }
}

/// The menu of a project: in its row in the sidebar, and in its head. Each entry that changes it
/// opens its sheet (`manage.rs`).
pub fn project_menu(
    id: &'static str,
    state: &Entity<AppState>,
    team: &Entity<TeamData>,
    project: &Project,
    cx: &App,
) -> AnyElement {
    let invite = way_to_invite(state, team, project, cx);
    let (app, team, project) = (state.clone(), team.clone(), project.clone());
    type Open = fn(&Entity<AppState>, &str, &mut Window, &mut App);
    parts::icon_button(id, icons::more(), "Rename, change folder, remove")
        .dropdown_menu(move |menu, _, _| {
            let item = |name: &'static str, open: Open| {
                let (app, id) = (app.clone(), project.id.clone());
                PopupMenuItem::new(name).on_click(move |_, window, cx| open(&app, &id, window, cx))
            };
            let menu = match project.is_open() {
                true => menu,
                false => {
                    let (app, root) = (app.clone(), project.root.clone());
                    menu.item(
                        PopupMenuItem::new("Open as a project")
                            .on_click(move |_, _, cx| manage::open_at(&app, root.clone(), cx)),
                    )
                }
            };
            let menu = match invite.clone() {
                Some(way) => {
                    let (app, team) = (app.clone(), team.clone());
                    menu.item(
                        PopupMenuItem::new("Invite people…")
                            .on_click(move |_, window, cx| way.go(&app, &team, window, cx)),
                    )
                }
                None => menu,
            };
            let menu = menu.item(item("Rename…", manage::open_rename));
            // An engine before 0.10.5 cannot give a project another folder.
            let menu = match project.opened {
                Some(true) => menu.item(item("Change folder…", manage::open_folder)),
                _ => menu,
            };
            let menu = menu.item(item("Services…", manage::open_services)).separator();
            let menu = match project.missing {
                true => menu,
                false => {
                    let folder = PathBuf::from(&project.root);
                    menu.item(PopupMenuItem::new("Show in Finder").on_click(move |_, _, cx| cx.reveal_path(&folder)))
                }
            };
            let path = project.root.clone();
            let menu = menu.item(PopupMenuItem::new("Copy path").on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(path.clone()));
            }));
            match project.opened.unwrap_or(project.made) {
                true => menu.separator().item(item("Remove from Argus…", manage::ask_remove)),
                false => menu,
            }
        })
        .into_any_element()
}

/// The parts of the project's workspace, over its page in the tab Team: there the sidebar has the
/// projects, and no rows for them.
pub fn workspace_parts(state: &Entity<AppState>, part: WorkspacePart) -> AnyElement {
    let app = state.clone();
    parts::segmented(
        "workspace-parts",
        WorkspacePart::ALL.iter().map(|part| part.label().into()).collect(),
        WorkspacePart::ALL.iter().position(|&one| one == part),
        move |ix, _, cx| {
            if let Some(&part) = WorkspacePart::ALL.get(ix) {
                app.update(cx, |s, cx| s.select_workspace_part(part, cx));
            }
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scope::{Known, tests::projects};

    #[test]
    fn the_tabs_follow_what_a_project_has() {
        let all = projects();
        let known = Known(&all);
        let (site, work) = (known.get("site").unwrap(), known.get("work").unwrap());
        let now = View::Part(ProjectPart::Board);
        let labels = |project: Option<&Project>, now| -> Vec<Vec<&'static str>> {
            let repository = project.map(|project| known.repository(project, None));
            let views = views(project, repository, now);
            views
                .iter()
                .map(|group| group.iter().map(|view| view.label()).collect())
                .collect()
        };
        assert_eq!(labels(None, now), [["Issues", "Chats", "Reviews"]]);
        let every: [&[&str]; 3] = [
            &["Issues", "Chats", "Reviews"],
            &["Changes", "Branches", "Worktrees", "Database", "Flame graph"],
            &["Team"],
        ];
        assert_eq!(labels(Some(site), now), every);
        assert_eq!(labels(Some(work), now), every, "a folder has those of its repositories");
        // A folder without any repository: nothing of git, unless it is what is shown.
        let plain = Project {
            holds: vec!["work".into()],
            ..work.clone()
        };
        assert_eq!(labels(Some(&plain), now)[1], ["Database", "Flame graph"]);
        let branches = View::Repo(RepoTab::Branches);
        assert_eq!(
            labels(Some(&plain), branches)[1],
            ["Branches", "Database", "Flame graph"]
        );
    }

    #[test]
    fn groups_stand_further_apart_than_the_tabs_in_them() {
        for width in [700., 720., 1000., 1600.] {
            let (tab, group) = gaps(width);
            assert!(group >= tab * 2., "{width}");
            assert_eq!(f32::from(tab) % 4., 0.);
            assert_eq!(f32::from(group) % 8., 0.);
        }
        assert!(gaps(720.).0 < gaps(1000.).0);
    }

    #[test]
    fn a_tab_says_nothing_about_nothing() {
        assert_eq!(count(0), Behind::Nothing);
        assert_eq!(count(9), Behind::Count(9));
    }

    #[test]
    fn invite_leads_to_the_workspace_or_makes_one() {
        let all = projects();
        let work = Known(&all).get("work").unwrap();
        let row = |role: &str| WorkspaceRow {
            id: "w1".into(),
            role: role.into(),
            ..Default::default()
        };
        assert_eq!(
            ask_to_invite(None, work),
            Some(Ask::NewWorkspace {
                project: Some("work".into())
            })
        );
        assert_eq!(
            ask_to_invite(Some(&row("admin")), work),
            Some(Ask::Invite { workspace: "w1".into() })
        );
        assert_eq!(ask_to_invite(Some(&row("viewer")), work), None);
    }

    #[test]
    fn a_tab_opens_what_it_names() {
        let mut place = Place::default();
        for group in views(projects().first(), projects().first(), View::Part(ProjectPart::Board)) {
            for view in group {
                view.show(&mut place);
                assert_eq!(View::of(&place), view);
            }
        }
    }
}
