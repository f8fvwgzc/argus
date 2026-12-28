//! The repository of the chosen project: a short header (its name, its state, where it is) over one of
//! five views, which the rows of the sidebar under the Repository icon pick: worktrees, branches, changes,
//! tables, flame graph. The views are created lazily and kept, like the shell keeps sections. The first
//! three share one [`ProjectData`] (the project's detail and commits); the other two ask for their own data
//! and keep the page's margin themselves ([`RepoTab::is_wide`]). No list stands beside any of them.
//!
//! A project the user made of a plain folder is no git repository: Worktrees, Branches and Changes then
//! say so in one calm sentence instead of asking git, and so does every view of one whose folder is
//! gone ([`no_repository`]).

use std::path::PathBuf;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AnyView, App, AppContext as _, ClipboardItem, Context, Entity, IntoElement, ParentElement as _, Render,
    Styled as _, Subscription, Task, Window, div, px,
};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::{h_flex, v_flex};

use super::data::ProjectData;
use super::style;
use super::{BranchesView, ProfilesView, ReviewView, TablesView, WorktreesView, selftest};
use crate::api::OLDER_ENGINE;
use crate::api::projects::{Project, session_status};
use crate::log::info;
use crate::state::{AppState, RepoTab};
use crate::theme::{self, Palette};
use crate::ui::{icons, parts, reader};

/// The selected project (`Place::project`).
pub struct ProjectView {
    state: Entity<AppState>,
    data: Entity<ProjectData>,
    worktrees: Option<Entity<WorktreesView>>,
    branches: Option<Entity<BranchesView>>,
    review: Option<Entity<ReviewView>>,
    tables: Option<Entity<TablesView>>,
    profiles: Option<Entity<ProfilesView>>,
    /// The view that was drawn last.
    shown: Option<RepoTab>,
    _selftest: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ProjectView {
    /// With the data the list of sessions shows too.
    pub fn new(
        state: Entity<AppState>,
        data: Entity<ProjectData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&data, |_, _, cx| cx.notify()),
        ];
        info!("projects: project view built");
        let tour = selftest().then(|| Self::selftest_tour(window, cx));
        Self {
            state,
            data,
            worktrees: None,
            branches: None,
            review: None,
            tables: None,
            profiles: None,
            shown: None,
            _selftest: tour,
            _subscriptions: subscriptions,
        }
    }

    /// `ARGUS_DESKTOP_SELFTEST=projects`: opens a session, then shows every view once.
    fn selftest_tour(window: &mut Window, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn_in(window, async move |this, cx| {
            let executor = cx.background_executor().clone();
            let pause = |ms: u64| executor.timer(Duration::from_millis(ms));
            pause(1500).await;
            let opened = this.update(cx, |this, cx| {
                let first = this.data.read(cx).listed().first().map(|s| s.id.clone());
                info!("selftest: opening a session: {}", first.is_some());
                if let Some(id) = first {
                    this.data.update(cx, |d, cx| d.open_session(id.into(), cx));
                }
            });
            if opened.is_err() {
                return;
            }
            pause(2500).await;
            for tab in RepoTab::ALL {
                let shown = this.update(cx, |this, cx| {
                    info!("selftest: showing {}", tab.label());
                    this.state.update(cx, |s, cx| s.set_repo_tab(tab, cx));
                });
                if shown.is_err() {
                    return;
                }
                pause(2500).await;
            }
            info!("selftest: done, every project view was shown");
        })
    }

    /// Reads a wide view's data again: it is shown after another one, or the user asks.
    fn reload_wide(&self, tab: RepoTab, cx: &mut App) {
        match (tab, &self.tables, &self.profiles) {
            (RepoTab::Tables, Some(view), _) => view.update(cx, |v, cx| v.reload(cx)),
            (RepoTab::Flame, _, Some(view)) => view.update(cx, |v, cx| v.reload(cx)),
            _ => {}
        }
    }

    fn tab_view(&mut self, tab: RepoTab, window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        let (state, data) = (self.state.clone(), self.data.clone());
        if self.shown.replace(tab) != Some(tab) {
            self.reload_wide(tab, cx);
        }
        match tab {
            RepoTab::Worktrees => self
                .worktrees
                .get_or_insert_with(|| cx.new(|cx| WorktreesView::new(state, data, cx)))
                .clone()
                .into(),
            RepoTab::Branches => self
                .branches
                .get_or_insert_with(|| cx.new(|cx| BranchesView::new(data, cx)))
                .clone()
                .into(),
            RepoTab::Changes => self
                .review
                .get_or_insert_with(|| cx.new(|cx| ReviewView::new(state, data, cx)))
                .clone()
                .into(),
            RepoTab::Tables => self
                .tables
                .get_or_insert_with(|| cx.new(|cx| TablesView::new(state, window, cx)))
                .clone()
                .into(),
            RepoTab::Flame => self
                .profiles
                .get_or_insert_with(|| cx.new(|cx| ProfilesView::new(state, window, cx)))
                .clone()
                .into(),
        }
    }

    /// The name, the state, where it is; refresh and More. What the project has in numbers is in the sidebar.
    fn header(&self, project: &Project, tab: RepoTab, cx: &Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let data = self.data.read(cx);
        // Where the page is, in words, as the strip of every full page says it.
        let mut lead = vec![
            div().flex_none().child("Repository").into_any_element(),
            div().flex_none().child("/").into_any_element(),
            div()
                .flex_none()
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(p.ink)
                .child(tab.label())
                .into_any_element(),
        ];
        if project.running > 0 {
            lead.push(style::status_word("project-running", session_status::RUNNING, &p));
        } else if project.waiting > 0 {
            lead.push(style::status_word("project-waiting", session_status::WAITING, &p));
        }

        let refresh = cx.weak_entity();
        let mut actions = vec![parts::refresh_button(
            "project-refresh",
            data.detail.loading,
            move |_, _, cx| {
                refresh
                    .update(cx, |this, cx| {
                        this.data.update(cx, |d, cx| d.reload(cx));
                        let tab = this.state.read(cx).place.repo_tab;
                        this.reload_wide(tab, cx);
                        if let (RepoTab::Changes, Some(view)) = (tab, &this.review) {
                            view.update(cx, |v, cx| v.reload(cx));
                        }
                    })
                    .ok();
            },
        )];
        if !project.missing {
            let root = project.root.clone();
            actions.push(
                parts::icon_button("project-menu", icons::more(), "More")
                    .dropdown_menu(move |menu, _, _| {
                        let (open, copy) = (PathBuf::from(&root), root.clone());
                        menu.item(PopupMenuItem::new("Show in Finder").on_click(move |_, _, cx| cx.reveal_path(&open)))
                            .item(PopupMenuItem::new("Copy path").on_click(move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()));
                            }))
                    })
                    .into_any_element(),
            );
        }

        let mut origin = vec![style::tilde(&project.root)];
        origin.extend(project.remote_url.clone().filter(|r| !r.is_empty()));
        let mut meta = vec![reader::fact(
            "project-origin",
            icons::dense::folder(),
            origin.join(" · "),
        )];
        if let Some(error) = &data.detail.error {
            meta.push(
                div()
                    .text_color(p.warn)
                    .truncate()
                    .child(format!("Showing the last answer: {error}"))
                    .into_any_element(),
            );
        }
        if project.missing {
            meta.push(missing_banner(project, &p));
        }
        parts::ReaderHeader {
            id: "project-header",
            lead,
            actions,
            title: parts::reader_title(project.name.clone()),
            meta,
        }
        .build(&p)
        .into_any_element()
    }
}

fn missing_banner(project: &Project, p: &Palette) -> AnyElement {
    let detail = if project.key_kind == "remote" {
        "The folder is gone. Sessions were joined to this project by its remote URL (inferred)."
    } else {
        "The folder is gone. Its sessions are still listed."
    };
    h_flex()
        .gap(theme::XS)
        .text_color(p.warn)
        .child(icons::dense::alert().size(px(12.)).flex_none())
        .child(detail)
        .into_any_element()
}

/// What a view says in place of its content for a project that has no repository to show: a plain
/// folder (the views of git have nothing there), or a plain folder that is gone (no view has). `None`:
/// the view is shown. A repository whose folder is gone keeps its views: its sessions name its branches.
fn no_repository(project: &Project, tab: RepoTab) -> Option<(&'static str, &'static str)> {
    if project.key_kind != "folder" {
        return None;
    }
    if project.missing {
        return Some((
            "The folder of this project is gone",
            "Argus keeps its sessions, issues and chats. Nothing else of it can be shown without the folder.",
        ));
    }
    (!tab.is_wide()).then_some((
        "Not a git repository",
        "This project is a plain folder. It has no worktrees, branches or changes to show.",
    ))
}

impl Render for ProjectView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let (project, supported, tab, error) = {
            let state = self.state.read(cx);
            (
                state.current_project().cloned(),
                state.projects_supported,
                state.place.repo_tab,
                state.projects_error.clone(),
            )
        };
        if supported == Some(false) && !super::fixtures::enabled() {
            return parts::empty_card(icons::folder(), "Projects need a newer Argus", OLDER_ENGINE, None, &p);
        }
        let Some(project) = project else {
            let detail = match error.filter(|_| !super::fixtures::enabled()) {
                Some(error) => format!("The project list did not load: {error}"),
                None => "Choose a project in the sidebar: its worktrees, branches and changes show here.".into(),
            };
            return parts::empty_card(icons::folder(), "Pick a project", detail, None, &p);
        };
        let header = self.header(&project, tab, cx);
        let body = match no_repository(&project, tab) {
            Some((title, text)) => parts::empty_card(icons::folder(), title, text, None, &p),
            None => self.tab_view(tab, window, cx).into_any_element(),
        };
        v_flex()
            .size_full()
            .child(header)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .bg(p.surface)
                    // A wide view has its scroll bar in the margin, so it keeps the margin itself.
                    .when(!tab.is_wide(), |s| s.px(theme::XXL))
                    .pt(theme::LG)
                    .child(body),
            )
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plain_folder_has_no_views_of_git() {
        let project = |kind: &str, missing: bool| Project {
            key_kind: kind.into(),
            missing,
            ..Default::default()
        };
        let shown = |project: &Project| RepoTab::ALL.map(|tab| no_repository(project, tab).is_none());
        // Worktrees, Branches, Changes, Tables, Flame graph.
        assert_eq!(shown(&project("git", false)), [true; 5]);
        assert_eq!(
            shown(&project("git", true)),
            [true; 5],
            "its sessions name its branches"
        );
        assert_eq!(shown(&project("remote", true)), [true; 5]);
        assert_eq!(shown(&project("folder", false)), [false, false, false, true, true]);
        assert_eq!(shown(&project("folder", true)), [false; 5]);
        // An engine that names no kind: as before.
        assert_eq!(shown(&project("", false)), [true; 5]);
        let (title, text) = no_repository(&project("folder", false), RepoTab::Branches).unwrap();
        assert_eq!(title, "Not a git repository");
        assert!(text.starts_with("This project is a plain folder."));
        let (title, _) = no_repository(&project("folder", true), RepoTab::Tables).unwrap();
        assert_eq!(title, "The folder of this project is gone");
    }
}
