//! The sidebar of the main window: the page's name, the search, the rows of the page, what the
//! proxy is doing, and the toolbar that changes the page (DESIGN.md section 2).
//!
//! ```text
//! ● ● ●  ▯ ‹ ›              hide the sidebar, back, forward
//!
//!  Projects
//!  ⌕ Search …          ⌘K
//!  ▤ All sessions     128     rows of the page; a click filters or opens
//!  ⌄ Projects
//!     ▢ repo-a      ●  24     rows of a group are smaller
//!     ▢ repo-b          7
//!
//!  ● Argus is not running     only while there is something to say
//! ───────────────────────
//!  ▦ ▭ ▣ ◉ ▥ ⑂          ⚙     icons only, each with a tooltip
//! ```

use std::collections::HashSet;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Subscription, Window, div, px,
};
use gpui_component::spinner::Spinner;
use gpui_component::tooltip::Tooltip;
use gpui_component::{Icon, Sizable as _, Size, h_flex, v_flex};

use super::board::BoardData;
use super::chats::{self, ChatData};
use super::live::LiveData;
use super::parts::{self, SidebarRow};
use super::projects::data::ProjectData;
use super::projects::{fixtures, style};
use super::reviewer::ReviewData;
use super::{icons, search, widgets};
use crate::api::OLDER_ENGINE;
use crate::api::projects::Project;
use crate::cli::DaemonAction;
use crate::state::{AppState, Connection, LiveFilter, Place, Rail, Section, SettingsPage};
use crate::theme::{self, Palette};

/// Groups that can be folded.
const PROJECTS: &str = "Projects";
const GONE: &str = "Deleted folders";

/// The sidebar.
pub struct Sidebar {
    state: Entity<AppState>,
    projects: Entity<ProjectData>,
    live: Entity<LiveData>,
    board: Entity<BoardData>,
    reviews: Entity<ReviewData>,
    chats: Entity<ChatData>,
    /// Groups that are folded.
    folded: HashSet<&'static str>,
    _subscriptions: Vec<Subscription>,
}

impl Sidebar {
    pub fn new(
        state: Entity<AppState>,
        projects: Entity<ProjectData>,
        live: Entity<LiveData>,
        board: Entity<BoardData>,
        reviews: Entity<ReviewData>,
        chats: Entity<ChatData>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&projects, |_, _, cx| cx.notify()),
            cx.observe(&live, |_, _, cx| cx.notify()),
            cx.observe(&board, |_, _, cx| cx.notify()),
            cx.observe(&reviews, |_, _, cx| cx.notify()),
            cx.observe(&chats, |_, _, cx| cx.notify()),
        ];
        Self {
            state,
            projects,
            live,
            board,
            reviews,
            chats,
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

    /// One row per project. `count` is the number shown; `None` leaves the project out.
    fn project_rows(
        &self,
        selected: Option<&SharedString>,
        missing: bool,
        count: impl Fn(&Project) -> Option<i64>,
        go: impl Fn(&mut Place, Option<SharedString>) + Clone + 'static,
        p: &Palette,
        cx: &App,
    ) -> Vec<AnyElement> {
        let state = self.state.read(cx);
        let dot = state.place.section.rail() == Rail::Projects;
        let mut rows = Vec::new();
        for project in state.projects_sorted() {
            if project.missing != missing {
                continue;
            }
            let Some(count) = count(project) else { continue };
            let id: SharedString = project.id.clone().into();
            let active = selected == Some(&id);
            let mark = (dot && (project.running > 0 || project.waiting > 0)).then(|| {
                style::dot(
                    SharedString::from(format!("sidebar-dot-{id}")),
                    state.project_dot(project).into(),
                    style::DOT,
                    p,
                )
            });
            let tip = project_tip(project);
            let row = SidebarRow::new(icons::folder(), project.name.clone(), active)
                .sub()
                .count(count)
                .mark(mark);
            let (go, state) = (go.clone(), self.state.clone());
            rows.push(
                row.build(SharedString::from(format!("sidebar-project-{id}")), p)
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .on_click(move |_, _, cx| {
                        // A click on the chosen one shows everything again.
                        let to = (!active).then(|| id.clone());
                        state.update(cx, |s, cx| s.go(|place| go(place, to), cx));
                    })
                    .into_any_element(),
            );
        }
        rows
    }

    /// The rows over the groups, and the groups.
    fn rows(&self, p: &Palette, cx: &Context<Self>) -> (Vec<AnyElement>, Vec<AnyElement>) {
        let state = self.state.read(cx);
        let place = &state.place;
        match place.section.rail() {
            Rail::Overview => (
                Section::PAGES
                    .iter()
                    .map(|&page| {
                        let row = SidebarRow::new(page_icon(page), page.label(), page == place.section);
                        self.row(format!("page-{}", page.key()), row, move |at| at.section = page, p)
                    })
                    .collect(),
                Vec::new(),
            ),
            Rail::Chat => {
                let new = SidebarRow::new(icons::plus(), "New chat", false);
                let new = self.row("chats-new", new, |at| at.chat = None, p);
                let all = SidebarRow::new(icons::messages(), "All chats", place.chat_project.is_none());
                let everything = self.row("chats-all", all, |at| at.chat_project = None, p);
                // Chats come a page at a time, so nobody can say how many a project has.
                let chats = self.chats.read(cx);
                let has_chats = |project: &Project| {
                    let is_of = |id: &Option<String>| id.as_ref() == Some(&project.id);
                    project.sessions > 0 || chats.open().iter().any(|chat| is_of(&chat.project_id))
                };
                let rows = self.project_rows(
                    place.chat_project.as_ref(),
                    false,
                    |project| has_chats(project).then_some(0),
                    |at, to| at.chat_project = to,
                    p,
                    cx,
                );
                (
                    vec![new, everything],
                    self.group(PROJECTS, rows, p, cx).into_iter().collect(),
                )
            }
            Rail::Projects => {
                let all = self.projects.read(cx).all.value.as_ref().map_or_else(
                    || state.projects_sorted().iter().map(|p| p.sessions).sum(),
                    |all| all.total,
                );
                let row = SidebarRow::new(icons::messages(), "All sessions", place.project.is_none()).count(all);
                let everything = self.row(
                    "projects-all",
                    row,
                    |at| {
                        at.project = None;
                        at.session = None;
                    },
                    p,
                );
                let pick = |at: &mut Place, to: Option<SharedString>| {
                    at.project = to;
                    at.session = None;
                };
                let of =
                    |missing| self.project_rows(place.project.as_ref(), missing, |p| Some(p.sessions), pick, p, cx);
                let groups = [(PROJECTS, of(false)), (GONE, of(true))];
                (
                    vec![everything],
                    groups
                        .into_iter()
                        .filter_map(|(name, rows)| self.group(name, rows, p, cx))
                        .collect(),
                )
            }
            Rail::Live => {
                let live = self.live.read(cx).live.clone();
                let rows = LiveFilter::ALL.map(|filter| {
                    let count = live
                        .as_ref()
                        .map_or(0, |l| l.sessions.iter().filter(|s| filter.takes(&s.status)).count());
                    let row = SidebarRow::new(filter_icon(filter), filter.label(), filter == place.live_filter)
                        .count(count as i64);
                    self.row(
                        format!("live-{filter:?}"),
                        row,
                        move |at| {
                            at.live_filter = filter;
                            at.live = None;
                        },
                        p,
                    )
                });
                (rows.into(), Vec::new())
            }
            Rail::Board => {
                let board = self.board.read(cx);
                let open = board.issues().iter().filter(|i| i.is_open()).count() as i64;
                let row = SidebarRow::new(icons::kanban(), "All projects", state.board_project().is_none()).count(open);
                let everything = self.row(
                    "board-all",
                    row,
                    |at| {
                        at.board = None;
                        at.issue = None;
                    },
                    p,
                );
                let pick = |at: &mut Place, to: Option<SharedString>| {
                    at.board = to;
                    at.issue = None;
                };
                let of = |missing: bool| {
                    self.project_rows(
                        state.board_project(),
                        missing,
                        |p| {
                            let open = board.open_count(&p.id) as i64;
                            // Folders that are gone are only listed while issues wait in them.
                            (!missing || open > 0).then_some(open)
                        },
                        pick,
                        p,
                        cx,
                    )
                };
                let groups = [(PROJECTS, of(false)), (GONE, of(true))];
                (
                    vec![everything],
                    groups
                        .into_iter()
                        .filter_map(|(name, rows)| self.group(name, rows, p, cx))
                        .collect(),
                )
            }
            Rail::Reviews => {
                let reviews = self.reviews.read(cx);
                let newest = |project: Option<&str>| -> Option<SharedString> {
                    let of = |r: &&crate::api::reviewer::AgentReview| project.is_none_or(|id| r.project_id == id);
                    reviews.reviews().iter().find(of).map(|r| r.id.clone().into())
                };
                let new = self.row(
                    "reviews-new",
                    SidebarRow::new(icons::plus(), "New review", place.review.is_none()),
                    |at| at.review = None,
                    p,
                );
                let first = newest(None);
                let shown = place.review.is_some() && place.review_project.is_none();
                let all =
                    SidebarRow::new(icons::pull_request(), "All reviews", shown).count(reviews.reviews().len() as i64);
                let everything = self.row(
                    "reviews-all",
                    all,
                    move |at| {
                        at.review_project = None;
                        at.review = at.review.take().or_else(|| first.clone());
                    },
                    p,
                );
                let of_project: Vec<(String, Option<SharedString>)> = state
                    .projects_sorted()
                    .iter()
                    .map(|p| (p.id.clone(), newest(Some(&p.id))))
                    .collect();
                let pick = move |at: &mut Place, to: Option<SharedString>| {
                    if let Some(id) = &to {
                        let newest = of_project.iter().find(|(project, _)| project == id.as_ref());
                        at.review = newest.and_then(|(_, review)| review.clone());
                    }
                    at.review_project = to;
                };
                let rows = self.project_rows(
                    place.review_project.as_ref(),
                    false,
                    |p| {
                        let n = reviews.reviews().iter().filter(|r| r.project_id == p.id).count();
                        (n > 0).then_some(n as i64)
                    },
                    pick,
                    p,
                    cx,
                );
                (
                    vec![new, everything],
                    self.group(PROJECTS, rows, p, cx).into_iter().collect(),
                )
            }
        }
    }

    /// The line over the toolbar: only while something happens or is wrong.
    fn status(&self, p: &Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let state = self.state.read(cx);
        let error = state
            .status
            .as_ref()
            .and_then(|s| s.settings_error.clone())
            .filter(|e| !e.is_empty());
        let update = state.update.as_ref().filter(|u| u.available);
        let dot = |color| div().size(px(7.)).rounded_full().bg(color).into_any_element();
        let busy = || {
            Spinner::new()
                .with_size(Size::Size(px(12.)))
                .color(p.dim)
                .into_any_element()
        };
        let (lead, text, page): (AnyElement, SharedString, Option<SettingsPage>) = match state.connection {
            _ if state.daemon_busy.is_some() => (
                busy(),
                state.daemon_busy.map_or("", DaemonAction::progress).into(),
                None,
            ),
            Connection::Connecting => (busy(), "Connecting…".into(), None),
            Connection::Down => (dot(p.bad), "Argus is not running".into(), Some(SettingsPage::Proxy)),
            Connection::Up => match (error, update) {
                (Some(error), _) => (dot(p.bad), error.into(), Some(SettingsPage::Proxy)),
                (None, Some(update)) => (
                    icons::download().size(px(12.)).into_any_element(),
                    match &update.latest {
                        Some(latest) => format!("Update to {latest}"),
                        None => "Update available".into(),
                    }
                    .into(),
                    Some(SettingsPage::Updates),
                ),
                (None, None) => return None,
            },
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
        let tip = text.clone();
        Some(
            h_flex()
                .id("sidebar-status")
                .flex_none()
                .pl(parts::status_inset())
                .pr(px(20.))
                .pt(theme::MD)
                .pb(theme::SM)
                .gap(theme::SM)
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .child(h_flex().flex_none().w(px(12.)).justify_center().child(lead))
                .child(div().flex_1().min_w_0().truncate().child(text))
                .children(start)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .when_some(page, |s, page| {
                    s.cursor_pointer()
                        .on_click(move |_, _, cx| open.update(cx, |s, cx| s.select_settings(page, cx)))
                })
                .into_any_element(),
        )
    }

    /// Icons only: the pages on the left, the settings on the right.
    fn toolbar(&self, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let current = state.place.section.rail();
        let live = state
            .projects
            .as_ref()
            .is_some_and(|all| all.projects.iter().any(|p| p.running > 0));
        let open_chats = self.chats.read(cx).open();
        let pages = Rail::ALL.map(|rail| {
            let works = match rail {
                Rail::Chat => open_chats.iter().any(|chat| chat.is_running()),
                Rail::Live => live,
                Rail::Board => self.board.read(cx).any_running(),
                Rail::Reviews => self.reviews.read(cx).any_running(),
                _ => false,
            };
            let waits = rail == Rail::Chat && open_chats.iter().any(|chat| chat.is_waiting());
            let live = match (waits, works) {
                (true, _) => Some(style::Live::NeedsYou),
                (false, true) => Some(style::Live::Working),
                (false, false) => None,
            };
            let dot = live.map(|live| style::dot(SharedString::from(format!("toolbar-dot-{rail:?}")), live, px(5.), p));
            let name = format!("{} ({})", rail.label(), rail.shortcut());
            let words = match chats::words::at_work(open_chats).filter(|_| rail == Rail::Chat) {
                Some(at_work) => format!("{name}\n{at_work}"),
                None => name,
            };
            let state = self.state.clone();
            parts::toolbar_button(
                SharedString::from(format!("toolbar-{rail:?}")),
                rail_icon(rail),
                rail == current,
                words,
                dot,
                p,
            )
            .on_click(move |_, _, cx| state.update(cx, |s, cx| s.select_rail(rail, cx)))
        });
        let state = self.state.clone();
        let settings = parts::toolbar_button("toolbar-settings", icons::settings(), false, "Settings (⌘,)", None, p)
            .on_click(move |_, _, cx| state.update(cx, |s, cx| s.select_settings(None, cx)));
        h_flex()
            .flex_none()
            .h(parts::FOOTER_HEIGHT)
            .pl(parts::toolbar_inset())
            .pr(px(parts::SIDEBAR_EDGE))
            .justify_between()
            .child(h_flex().gap(px(2.)).children(pages))
            .child(settings)
            .into_any_element()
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

/// Icon of a toolbar button.
pub fn rail_icon(rail: Rail) -> Icon {
    match rail {
        Rail::Overview => icons::dashboard(),
        Rail::Chat => icons::messages(),
        Rail::Projects => icons::folder(),
        Rail::Live => icons::radio(),
        Rail::Board => icons::kanban(),
        Rail::Reviews => icons::pull_request(),
    }
}

fn page_icon(page: Section) -> Icon {
    match page {
        Section::Overview => icons::chart(),
        Section::Sessions => icons::layers(),
        Section::Savings => icons::scissors(),
        Section::Rules => icons::sliders(),
        Section::Cache => icons::database(),
        Section::Folders => icons::folder(),
        Section::Replay => icons::history(),
        _ => icons::note(),
    }
}

fn filter_icon(filter: LiveFilter) -> Icon {
    match filter {
        LiveFilter::All => icons::radio(),
        LiveFilter::Running => icons::terminal(),
        LiveFilter::Waiting => icons::message(),
        LiveFilter::Finished => icons::check(),
    }
}

impl Render for Sidebar {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let rail = self.state.read(cx).place.section.rail();
        let (rows, groups) = self.rows(&p, cx);
        let note = (matches!(rail, Rail::Projects | Rail::Board) && groups.is_empty())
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
        let toolbar = self.toolbar(&p, cx);
        let search = parts::search_field("sidebar-search", "Search", "⌘K", &p).on_click(|_, _, cx| search::open(cx));
        v_flex()
            .flex_none()
            .w(theme::SIDEBAR_WIDTH)
            .h_full()
            .bg(p.sidebar)
            .border_r_1()
            .border_color(p.sidebar_line)
            .text_color(p.sidebar_ink)
            .child(parts::WindowControls)
            .child(
                h_flex()
                    .flex_none()
                    .h(px(44.))
                    .pt(theme::XS)
                    .pb(theme::LG)
                    .pr(px(20.))
                    .child(parts::sidebar_title(rail.label(), window)),
            )
            .child(
                div()
                    .flex_none()
                    .px(px(parts::SIDEBAR_EDGE))
                    .pb(theme::MD)
                    .child(search),
            )
            .child(
                v_flex()
                    .flex_none()
                    .px(px(parts::SIDEBAR_EDGE))
                    .pb(theme::XS)
                    .gap(theme::XS)
                    .children(rows),
            )
            .child(
                v_flex()
                    .id(SharedString::from(format!("sidebar-groups-{rail:?}")))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(parts::SIDEBAR_EDGE))
                    .pb(theme::LG)
                    .gap(theme::XS)
                    .children(groups)
                    .children(note),
            )
            .child(
                v_flex()
                    .flex_none()
                    .border_t_1()
                    .border_color(p.sidebar_line)
                    .children(status)
                    .child(toolbar),
            )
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
