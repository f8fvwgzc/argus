//! Project view: what the project is, and its worktrees, branches, changes, tables and flame graphs as text
//! tabs. The views are created lazily and kept, like the shell keeps sections. The first three share one
//! [`ProjectData`] (the project's detail and commits); the other two ask for their own data and take the
//! whole width ([`ProjectTab::is_wide`]).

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
use crate::state::{AppState, ProjectTab};
use crate::theme::{self, Palette};
use crate::ui::{icons, parts, reader, widgets};

/// The selected project (`Place::project`).
pub struct ProjectView {
    state: Entity<AppState>,
    data: Entity<ProjectData>,
    worktrees: Option<Entity<WorktreesView>>,
    branches: Option<Entity<BranchesView>>,
    review: Option<Entity<ReviewView>>,
    tables: Option<Entity<TablesView>>,
    profiles: Option<Entity<ProfilesView>>,
    /// The tab that was drawn last.
    shown: Option<ProjectTab>,
    _selftest: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ProjectView {
    /// With the data the list column shows too.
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
            for tab in ProjectTab::ALL {
                let shown = this.update(cx, |this, cx| {
                    info!("selftest: showing {}", tab.label());
                    this.state.update(cx, |s, cx| {
                        s.read_session(None, cx);
                        s.set_project_tab(tab, cx);
                    });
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
    fn reload_wide(&self, tab: ProjectTab, cx: &mut App) {
        match (tab, &self.tables, &self.profiles) {
            (ProjectTab::Tables, Some(view), _) => view.update(cx, |v, cx| v.reload(cx)),
            (ProjectTab::Flame, _, Some(view)) => view.update(cx, |v, cx| v.reload(cx)),
            _ => {}
        }
    }

    fn tab_view(&mut self, tab: ProjectTab, window: &mut Window, cx: &mut Context<Self>) -> AnyView {
        let (state, data) = (self.state.clone(), self.data.clone());
        if self.shown.replace(tab) != Some(tab) {
            self.reload_wide(tab, cx);
        }
        match tab {
            ProjectTab::Worktrees => self
                .worktrees
                .get_or_insert_with(|| cx.new(|cx| WorktreesView::new(state, data, cx)))
                .clone()
                .into(),
            ProjectTab::Branches => self
                .branches
                .get_or_insert_with(|| cx.new(|cx| BranchesView::new(data, cx)))
                .clone()
                .into(),
            ProjectTab::Review => self
                .review
                .get_or_insert_with(|| cx.new(|cx| ReviewView::new(state, data, cx)))
                .clone()
                .into(),
            ProjectTab::Tables => self
                .tables
                .get_or_insert_with(|| cx.new(|cx| TablesView::new(state, window, cx)))
                .clone()
                .into(),
            ProjectTab::Flame => self
                .profiles
                .get_or_insert_with(|| cx.new(|cx| ProfilesView::new(state, window, cx)))
                .clone()
                .into(),
        }
    }

    fn header(&self, project: &Project, cx: &Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        let data = self.data.read(cx);
        let mut lead = vec![
            icons::folder().size(px(15.)).flex_none().into_any_element(),
            div().flex_none().child("Project").into_any_element(),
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
                        let tab = this.state.read(cx).place.project_tab;
                        this.reload_wide(tab, cx);
                        if let (ProjectTab::Review, Some(view)) = (tab, &this.review) {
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

        let mut counts = vec![widgets::counted(project.sessions, "session")];
        for (n, word) in [(project.running, "running"), (project.waiting, "waiting")] {
            if n > 0 {
                counts.push(format!("{n} {word}"));
            }
        }
        if project.worktrees > 0 {
            counts.push(widgets::counted(project.worktrees, "worktree"));
        }
        if let Some(graph) = &project.graph {
            counts.push(format!(
                "graph of {} and {}",
                widgets::counted(graph.files, "file"),
                widgets::counted(graph.symbols, "symbol")
            ));
        }
        let mut meta = vec![reader::fact("project-counts", icons::messages(), counts.join(" · "))];
        let mut origin = vec![style::tilde(&project.root)];
        origin.extend(project.remote_url.clone().filter(|r| !r.is_empty()));
        meta.push(reader::fact("project-origin", icons::folder(), origin.join(" · ")));
        let mut facts = Vec::new();
        if let Some(branch) = project.default_branch.as_ref().filter(|b| !b.is_empty()) {
            facts.push(format!("default branch {branch}"));
        }
        if project.last_activity > 0 {
            let now = widgets::unix_now();
            facts.push(format!("active {}", widgets::ago(project.last_activity, now)));
        }
        if !facts.is_empty() {
            meta.push(reader::fact("project-branch", icons::git_branch(), facts.join(" · ")));
        }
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
        let state = self.state.clone();
        let selected = self.state.read(cx).place.project_tab;
        let at = ProjectTab::ALL.iter().position(|t| *t == selected).unwrap_or(0);
        meta.push(parts::text_tabs(
            "project-tabs",
            ProjectTab::ALL.map(|t| (t.label().into(), None)).into(),
            at,
            &p,
            move |ix, _, cx| state.update(cx, |s, cx| s.set_project_tab(ProjectTab::ALL[ix], cx)),
        ));
        parts::ReaderHeader {
            id: "project-header",
            lead,
            actions,
            title: parts::reader_title(project.name.clone()),
            meta,
        }
        .build(&p)
        .pb_0()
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
        .child(icons::alert().size(px(12.)).flex_none())
        .child(detail)
        .into_any_element()
}

impl Render for ProjectView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let (project, supported, tab, error) = {
            let state = self.state.read(cx);
            (
                state.current_project().cloned(),
                state.projects_supported,
                state.place.project_tab,
                state.projects_error.clone(),
            )
        };
        if supported == Some(false) && !super::fixtures::enabled() {
            return parts::empty_card(icons::folder(), "Projects need a newer Argus", OLDER_ENGINE, None, &p);
        }
        let Some(project) = project else {
            let detail = match error.filter(|_| !super::fixtures::enabled()) {
                Some(error) => format!("The project list did not load: {error}"),
                None => "Choose a project in the sidebar. Projects come from the folders Codex worked in.".into(),
            };
            return parts::empty_card(icons::folder(), "Pick a project", detail, None, &p);
        };
        let header = self.header(&project, cx);
        let body = self.tab_view(tab, window, cx);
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
