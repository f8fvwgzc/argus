//! The list column of Projects: the sessions of the selected project, or of every project,
//! newest first and grouped by day. A click reads the session. While the project is narrowed to
//! one of its services (`service.rs`), only the sessions of that service are listed, and a quiet
//! line under the head says so and shows all again.
//!
//! Titles are prompt text: never logged.

use gpui::{
    AnyElement, Context, Entity, InteractiveElement as _, IntoElement, ListAlignment, ListOffset, ListState,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    list, px,
};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::skeleton::Skeleton;
use gpui_component::tooltip::Tooltip;
use gpui_component::v_flex;

use super::data::ProjectData;
use super::{service, style};
use crate::api::OLDER_ENGINE;
use crate::api::projects::CodexSession;
use crate::log::info;
use crate::scope::Known;
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::{icons, parts, widgets};

/// A line of the list.
#[derive(Debug, Clone, PartialEq)]
enum Item {
    Day(SharedString),
    Session(Row),
}

/// Whose the sessions of the list are: of one repository (`None`), or of several, where each row
/// says which one it is of.
#[derive(Clone, Copy)]
struct Of<'a>(Option<Known<'a>>);

/// A session as the list shows it.
#[derive(Debug, Clone, PartialEq)]
struct Row {
    id: SharedString,
    title: SharedString,
    /// The project, or the branch when the list is of one repository.
    badge: SharedString,
    client: String,
    status: String,
    updated_at: i64,
}

impl Row {
    fn new(session: &CodexSession, of: Of) -> Self {
        let named = || Some(of.0?.get(&session.project_id)?.name.clone());
        let badge = match of.0 {
            None => session.branch.clone().unwrap_or_default(),
            Some(_) if session.project.is_empty() => named().unwrap_or_default(),
            Some(_) => session.project.clone(),
        };
        Self {
            id: session.id.clone().into(),
            title: session_title(&session.title),
            badge: badge.into(),
            client: session.client.clone(),
            status: session.status.clone(),
            updated_at: session.updated_at,
        }
    }
}

/// A session's title as it is shown.
pub fn session_title(title: &str) -> SharedString {
    let title = widgets::task_name(title);
    if title.is_empty() {
        "Untitled session".into()
    } else {
        title.into()
    }
}

/// The sessions that are listed while the project is narrowed to the service `only` (a path):
/// those that worked in its folder. All of them while it is not narrowed.
fn of_service<'a>(sessions: Vec<&'a CodexSession>, only: Option<&str>) -> Vec<&'a CodexSession> {
    let takes = |session: &&CodexSession| service::takes(only, &session.service);
    sessions.into_iter().filter(takes).collect()
}

/// The sessions under the day they were last active on.
fn items(sessions: &[&CodexSession], of: Of, now: i64) -> Vec<Item> {
    let mut items = Vec::with_capacity(sessions.len() + 6);
    let mut day = String::new();
    for session in sessions {
        let group = widgets::day_group(session.updated_at, now);
        if group != day {
            items.push(Item::Day(group.clone().into()));
            day = group;
        }
        items.push(Item::Session(Row::new(session, of)));
    }
    items
}

/// The list column of Projects > Chats > Sessions.
pub struct SessionListView {
    state: Entity<AppState>,
    data: Entity<ProjectData>,
    /// The project the items belong to.
    project: Option<SharedString>,
    /// The name of the service the list is narrowed to.
    only: Option<SharedString>,
    items: Vec<Item>,
    list: ListState,
    logged: bool,
    _subscriptions: Vec<Subscription>,
}

impl SessionListView {
    pub fn new(state: Entity<AppState>, data: Entity<ProjectData>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |this: &mut Self, _, cx| this.follow(cx)),
            cx.observe(&data, |this, _, cx| this.follow(cx)),
        ];
        let mut view = Self {
            state,
            data,
            project: None,
            only: None,
            items: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(600.)),
            logged: false,
            _subscriptions: subscriptions,
        };
        view.follow(cx);
        view
    }

    /// Takes the sessions; the list stays where it was scrolled to unless another project came.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let data = self.data.read(cx);
        let project = data.project_id.clone();
        let state = self.state.read(cx);
        let (only, name) = service::chosen(state).unzip();
        let of = Of((!state.scope().is_one()).then(|| state.known()));
        let listed = of_service(data.listed(), only.as_deref().filter(|_| project.is_some()));
        let items = items(&listed, of, widgets::unix_now());
        self.only = name.filter(|_| project.is_some());
        let other = project != self.project;
        if other || items != self.items {
            let top = (!other).then(|| self.list.logical_scroll_top());
            self.list.splice(0..self.items.len(), items.len());
            self.list.scroll_to(top.unwrap_or(ListOffset {
                item_ix: 0,
                offset_in_item: px(0.),
            }));
            self.items = items;
            self.project = project;
        }
        if !self.logged && !self.items.is_empty() {
            self.logged = true;
            info!("projects: session list built, {} lines", self.items.len());
        }
        cx.notify();
    }

    fn line(&mut self, ix: usize, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let p = theme::palette(cx);
        match self.items.get(ix) {
            None => div().into_any_element(),
            Some(Item::Day(name)) => parts::list_section(name.clone(), &p).into_any_element(),
            Some(Item::Session(row)) => {
                let selected = self.state.read(cx).place.session.as_ref() == Some(&row.id);
                let (data, id) = (self.data.clone(), row.id.clone());
                div()
                    .w_full()
                    .px(theme::SM)
                    .child(
                        session_row("session", row, selected, &p)
                            .on_click(move |_, _, cx| data.update(cx, |d, cx| d.open_session(id.clone(), cx))),
                    )
                    .into_any_element()
            }
        }
    }

    fn header(&self, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let data = self.data.read(cx);
        let sessions = self.items.iter().filter(|i| matches!(i, Item::Session(_))).count() as i64;
        let (total, loading) = match &data.project_id {
            Some(_) => (sessions, data.detail.loading),
            None => (
                data.all.value.as_ref().map_or(0, |a| a.total.max(sessions)),
                data.all.loading,
            ),
        };
        let words = match (total, sessions < total) {
            (0, _) => "Sessions".into(),
            (1, _) => "1 session".into(),
            (n, true) => format!("{} sessions, the newest {} shown", widgets::n(n), widgets::n(sessions)),
            (n, false) => format!("{} sessions", widgets::n(n)),
        };
        let mut actions = Vec::new();
        if data.project_id.is_some() {
            let (data, on) = (self.data.clone(), data.show_background);
            actions.push(
                parts::icon_button("sessions-menu", icons::more(), "What is listed")
                    .dropdown_menu(move |menu, _, _| {
                        let data = data.clone();
                        menu.item(
                            PopupMenuItem::new("Show background sessions")
                                .checked(on)
                                .on_click(move |_, _, cx| data.update(cx, |d, cx| d.set_show_background(!on, cx))),
                        )
                    })
                    .into_any_element(),
            );
        }
        let refresh = self.data.clone();
        actions.push(parts::refresh_button("sessions-refresh", loading, move |_, _, cx| {
            refresh.update(cx, |d, cx| d.refresh(cx))
        }));
        parts::list_header(words, actions, p).into_any_element()
    }

    /// Instead of rows: loading, why not, or nothing yet.
    fn blank(&self, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let data = self.data.read(cx);
        let (loading, error) = match &data.project_id {
            Some(_) => (data.detail.value.is_none(), data.detail.error.clone()),
            None => (data.all.value.is_none(), data.all.error.clone()),
        };
        let fixtures = super::fixtures::enabled();
        let (title, text): (&str, SharedString) = if state.projects_supported == Some(false) && !fixtures {
            ("A newer Argus is needed", OLDER_ENGINE.into())
        } else if let Some(error) = error.filter(|_| loading) {
            ("The sessions did not load", error)
        } else if loading && state.is_up() {
            return loading_rows(p);
        } else if let Some(name) = &self.only {
            (
                "No sessions here",
                format!("What Codex does in the folder of {name} shows up here.").into(),
            )
        } else {
            ("No sessions", "What you do in Codex shows up here.".into())
        };
        div()
            .size_full()
            .px(theme::XXL)
            .pt(px(64.))
            .child(parts::placeholder(icons::inbox(), title, text, None, p))
            .into_any_element()
    }
}

/// Grey rows while the first answer is on its way.
pub fn loading_rows(_p: &Palette) -> AnyElement {
    v_flex()
        .px(theme::XXL)
        .pt(theme::LG)
        .gap(px(26.))
        .children((0..7).map(|i| {
            v_flex()
                .gap(theme::SM)
                .child(Skeleton::new().w(px(240. - 34. * (i % 3) as f32)).h(px(13.)))
                .child(Skeleton::new().w(px(120.)).h(px(9.)))
        }))
        .into_any_element()
}

/// The two lines of a session.
fn session_row(id: &'static str, row: &Row, selected: bool, p: &Palette) -> gpui::Stateful<gpui::Div> {
    let client = client_name(&row.client);
    let mut meta = vec![
        div()
            .id(SharedString::from(format!("session-client-{}", row.id)))
            .flex_none()
            .child(client_icon(&row.client).size(px(15.)))
            .tooltip(move |window, cx| Tooltip::new(client).build(window, cx))
            .into_any_element(),
    ];
    if !row.badge.is_empty() {
        meta.push(parts::badge(row.badge.clone(), p));
    }
    meta.push(parts::spacer());
    meta.push(state_and_time(&row.id, &row.status, row.updated_at, p));
    parts::list_row(
        SharedString::from(format!("{id}-{}", row.id)),
        selected,
        row.title.clone(),
        meta,
        p,
    )
}

/// What a session does now, or when it did something last.
pub fn state_and_time(id: &str, status: &str, updated_at: i64, p: &Palette) -> AnyElement {
    if style::is_live_status(status) {
        return style::status_word(SharedString::from(format!("session-state-{id}")), status, p);
    }
    let full = widgets::when_long(updated_at);
    div()
        .id(SharedString::from(format!("session-time-{id}")))
        .flex_none()
        .child(widgets::when_short(updated_at, widgets::unix_now()))
        .tooltip(move |window, cx| Tooltip::new(full.clone()).build(window, cx))
        .into_any_element()
}

/// Where a session was started.
pub fn client_icon(client: &str) -> gpui_component::Icon {
    match client {
        "cli" | "exec" => icons::terminal(),
        "ide" => icons::file(),
        _ => icons::message(),
    }
}

/// The same in words.
fn client_name(client: &str) -> &'static str {
    match client {
        "argus" => "Argus",
        "desktop" => "Codex app",
        "cli" => "Terminal",
        "exec" => "codex exec",
        "ide" => "Editor",
        _ => "Codex",
    }
}

impl Render for SessionListView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let body = if self.items.is_empty() {
            self.blank(&p, cx)
        } else {
            list(
                self.list.clone(),
                cx.processor(|this, ix: usize, window, cx| this.line(ix, window, cx)),
            )
            .size_full()
            .into_any_element()
        };
        v_flex().size_full().child(self.header(&p, cx)).child(
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .child(body)
                .vertical_scrollbar(&self.list),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session(id: &str, updated_at: i64) -> CodexSession {
        CodexSession {
            id: id.into(),
            project: "shop".into(),
            branch: Some("main".into()),
            updated_at,
            ..Default::default()
        }
    }

    #[test]
    fn sessions_stand_under_their_day() {
        let now = widgets::unix_now();
        let (a, b, c) = (
            session("a", now),
            session("b", now - 1),
            session("c", now - 40 * 86_400),
        );
        let lines = items(&[&a, &b, &c], Of(Some(Known(&[]))), now);
        // "a" and "b" can fall on two days when the test runs at midnight.
        let days = lines.iter().filter(|i| matches!(i, Item::Day(_))).count();
        assert!((2..=3).contains(&days), "{lines:?}");
        assert_eq!(lines[0], Item::Day("Today".into()));
        assert!(matches!(&lines[1], Item::Session(row) if row.id == "a" && row.badge == "shop"));
        let inside = items(&[&a], Of(None), now);
        assert!(matches!(&inside[1], Item::Session(row) if row.badge == "main"));
    }

    #[test]
    fn a_narrowed_project_lists_the_sessions_of_its_service() {
        let in_service = |id: &str, service: &str| CodexSession {
            service: service.into(),
            ..session(id, 0)
        };
        let (a, b, c) = (
            in_service("a", "apps/api"),
            in_service("b", "apps/web"),
            in_service("c", ""),
        );
        let ids = |only: Option<&str>| -> Vec<&str> {
            let listed = of_service(vec![&a, &b, &c], only);
            listed.iter().map(|s| s.id.as_str()).collect()
        };
        assert_eq!(ids(None), ["a", "b", "c"]);
        assert_eq!(ids(Some("apps/api")), ["a"]);
        assert_eq!(ids(Some("packages/ui")), Vec::<&str>::new());
    }

    #[test]
    fn a_session_says_where_it_was_started() {
        assert_eq!(client_name("argus"), "Argus");
        assert_eq!(client_name("cli"), "Terminal");
        assert_eq!(client_name("a new one"), "Codex");
    }

    #[test]
    fn a_session_without_a_title_has_a_name() {
        assert_eq!(session_title("  "), "Untitled session");
        assert_eq!(session_title("Fix it"), "Fix it");
        assert_eq!(
            session_title("Issue #1: Round half up Write a concrete plan for this issue. Read th…"),
            "Issue #1: Round half up"
        );
        assert_eq!(session_title("Issue #2: Fix it Do the work o…"), "Issue #2: Fix it");
        assert_eq!(session_title("Issue #3: Do the work"), "Issue #3: Do the work");
        assert_eq!(
            session_title("Write a concrete plan for this issue"),
            "Write a concrete plan for this issue"
        );
    }

    #[test]
    fn a_session_of_one_task_or_of_its_rewriting_is_named_after_it() {
        use crate::ui::widgets::board_texts;
        let one_line = |text: &str| text.split_whitespace().collect::<Vec<_>>().join(" ");
        // The rewriting of a task has a session of its own in the CLI: whole, and cut as a title is.
        let asked = board_texts::refine();
        assert_eq!(session_title(&asked), "Rewrite task 2: Fix the cache");
        let cut = format!("{}…", &one_line(&asked)[..72]);
        assert_eq!(session_title(&cut), "Rewrite task 2: Fix the cache");
        // A session that begins with one task of a plan, and the thread of an issue, whose
        // first turn was a task: that one keeps the issue's name.
        assert_eq!(session_title(&board_texts::queue_next()), "Task 2: Say so");
        assert_eq!(session_title(&board_texts::queue_first()), "Issue #1: Fix the cache");
        let cut = format!("{}…", &one_line(&board_texts::queue_first())[..64]);
        assert_eq!(session_title(&cut), "Issue #1: Fix the cache");
    }
}
