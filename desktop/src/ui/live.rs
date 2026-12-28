//! Conversations > Live: the Codex sessions that run, wait or just finished, of the chosen project
//! or of every project, and the transcript of the selected one as it grows.
//!
//! [`LiveData`] asks `GET live` every second while Live is shown in a visible window, and every
//! three seconds for the list on the Dashboard. The shell draws [`LiveListView`] in the list column,
//! under the control that picks the kind of conversation, and [`LiveView`] beside it; both read the
//! same data. Which of the sessions are listed (all, running, waiting, just finished) is picked in
//! the list's own header. While the chosen project is narrowed to one of its services, only the
//! sessions of that service are listed, and a quiet line under the head says so.
//!
//! In a window with room for both, the first session of the list is shown before one is picked.
//! A narrow window has no room for the list beside a conversation: there the content waits for
//! a pick, and the list gives way once one is made (`AppState::shows_list`).

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::v_flex;

use super::projects::data::{Fetch, fetch};
use super::projects::sessions::{loading_rows, session_title, state_and_time};
use super::projects::{service, style};
use super::reader::{SessionInfo, session_header};
use super::transcript::TranscriptView;
use super::{icons, parts, widgets};
use crate::api::projects::{LiveResponse, LiveSession, live_path, session_status};
use crate::state::{AppState, LiveFilter};
use crate::theme::{self, Palette};

/// How often the sessions are asked for: while Live is on the screen, while the Dashboard lists
/// them, else not at all.
fn every(live: bool, dashboard: bool) -> Option<Duration> {
    match (live, dashboard) {
        (true, _) => Some(Duration::from_secs(1)),
        (false, true) => Some(Duration::from_secs(3)),
        (false, false) => None,
    }
}

/// The sessions of `GET live`, shared by the list and the content.
pub struct LiveData {
    state: Entity<AppState>,
    pub live: Option<Arc<LiveResponse>>,
    pub error: Option<SharedString>,
    hash: u64,
    every: Option<Duration>,
    poll: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl LiveData {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![cx.observe(&state, |this, _, cx| this.follow(cx))];
        let mut data = Self {
            state,
            live: None,
            error: None,
            hash: 0,
            every: None,
            poll: None,
            _subscriptions: subscriptions,
        };
        data.follow(cx);
        data
    }

    /// Polls while the sessions are on screen, and stops when they are not.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let wanted = {
            let state = self.state.read(cx);
            every(state.shows_live(), state.shows_dashboard())
        };
        if wanted == self.every {
            return;
        }
        self.every = wanted;
        self.poll = None;
        if let Some(every) = wanted {
            let client = self.state.read(cx).client();
            self.poll = Some(cx.spawn(async move |weak, cx| {
                loop {
                    let Ok(previous) = weak.read_with(cx, |this, _| this.hash) else {
                        return;
                    };
                    let client = client.clone();
                    let answer = cx
                        .background_spawn(async move { fetch::<LiveResponse>(&client, live_path(), previous) })
                        .await;
                    let applied = weak.update(cx, |this, cx| {
                        let failed_before = this.error.is_some();
                        match answer {
                            Ok(Fetch::Changed(live, hash)) => {
                                (this.live, this.hash, this.error) = (Some(live), hash, None);
                                cx.notify();
                            }
                            Ok(Fetch::Unchanged) => {
                                this.error = None;
                                if failed_before {
                                    cx.notify();
                                }
                            }
                            Err(error) => {
                                let text: SharedString = error.to_string().into();
                                if this.error.as_ref() != Some(&text) {
                                    this.error = Some(text);
                                    cx.notify();
                                }
                            }
                        }
                    });
                    if applied.is_err() {
                        return;
                    }
                    cx.background_executor().timer(every).await;
                }
            }));
        }
    }

    /// The selected session, or the first one that is listed while none is selected.
    pub fn selected<'a>(&'a self, shown: &Shown, wanted: Option<&SharedString>) -> Option<&'a LiveSession> {
        selected_in(self.live.as_ref()?, shown, wanted)
    }
}

/// The session of `live` that is shown: the one that was picked, else the first that is listed,
/// and none of them where the content waits for a pick.
fn selected_in<'a>(live: &'a LiveResponse, shown: &Shown, wanted: Option<&SharedString>) -> Option<&'a LiveSession> {
    match wanted {
        Some(id) => live.sessions.iter().find(|s| s.id == id.as_ref()),
        None if shown.waits => None,
        None => listed(live, shown).first().copied(),
    }
}

fn is_active(session: &LiveSession) -> bool {
    matches!(
        session.status.as_str(),
        session_status::RUNNING | session_status::WAITING | session_status::STALLED
    )
}

/// Which of the live sessions are listed: those the filter takes, of the chosen project or of all.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Shown {
    filter: LiveFilter,
    project: Option<SharedString>,
    /// The service the project is narrowed to: its path.
    service: Option<String>,
    /// Nothing is shown before a session is picked: the window is narrow, and the list is there
    /// to pick from.
    waits: bool,
}

impl Shown {
    /// What the place asks for.
    fn of(state: &AppState) -> (Self, Option<SharedString>) {
        let shown = Self {
            filter: state.place.live_filter,
            project: state.chosen_project().cloned(),
            service: service::chosen(state).map(|(path, _)| path),
            // Only beside its list: with the list hidden there is nothing to pick from.
            waits: state.is_narrow() && state.shows_list(),
        };
        (shown, state.place.live.clone())
    }

    fn takes(&self, session: &LiveSession) -> bool {
        let of_project = self
            .project
            .as_deref()
            .is_none_or(|id| session.project_id.as_deref() == Some(id));
        of_project && service::takes(self.service.as_deref(), &session.service) && self.filter.takes(&session.status)
    }
}

/// The sessions that are listed.
fn listed<'a>(live: &'a LiveResponse, shown: &Shown) -> Vec<&'a LiveSession> {
    live.sessions.iter().filter(|s| shown.takes(s)).collect()
}

/// The list column of Live: what runs or waits, then what just finished.
pub struct LiveListView {
    state: Entity<AppState>,
    data: Entity<LiveData>,
    _subscriptions: Vec<Subscription>,
}

impl LiveListView {
    pub fn new(state: Entity<AppState>, data: Entity<LiveData>, cx: &mut Context<Self>) -> Self {
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&data, |_, _, cx| cx.notify()),
        ];
        Self {
            state,
            data,
            _subscriptions: subscriptions,
        }
    }

    fn row(&self, session: &LiveSession, selected: bool, p: &Palette) -> AnyElement {
        let id: SharedString = session.id.clone().into();
        let state = self.state.clone();
        let mut meta = Vec::new();
        if let Some(project) = &session.project {
            meta.push(parts::badge(project.clone(), p));
        }
        if session.started_at > 0 && is_active(session) {
            let elapsed = (widgets::unix_now() - session.started_at).max(0);
            meta.push(
                div()
                    .flex_none()
                    .child(style::duration(elapsed / 60 * 60_000))
                    .into_any_element(),
            );
        }
        meta.push(parts::spacer());
        meta.push(state_and_time(&session.id, &session.status, session.updated_at, p));
        parts::list_row(
            SharedString::from(format!("live-{id}")),
            selected,
            session_title(&session.title),
            meta,
            p,
        )
        .on_click(move |_, _, cx| state.update(cx, |s, cx| s.go(|place| place.live = Some(id.clone()), cx)))
        .into_any_element()
    }

    /// Which of them are listed: all, or those in one state.
    fn filter_menu(&self, filter: LiveFilter) -> AnyElement {
        let state = self.state.clone();
        parts::icon_button("live-filter", icons::list_filter(), "What is listed")
            .dropdown_menu(move |mut menu, _, _| {
                for to in LiveFilter::ALL {
                    let state = state.clone();
                    menu = menu.item(
                        PopupMenuItem::new(to.label())
                            .checked(to == filter)
                            .on_click(move |_, _, cx| {
                                state.update(cx, |s, cx| {
                                    s.go(
                                        |place| {
                                            place.live_filter = to;
                                            place.live = None;
                                        },
                                        cx,
                                    )
                                })
                            }),
                    );
                }
                menu
            })
            .into_any_element()
    }
}

impl Render for LiveListView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let (shown, wanted) = Shown::of(self.state.read(cx));
        let filter = shown.filter;
        let data = self.data.read(cx);
        let selected = data.selected(&shown, wanted.as_ref()).map(|s| s.id.clone());
        let (body, subtitle) = match &data.live {
            None => match &data.error {
                Some(error) => (note("Live is not available", error.clone(), &p), String::new()),
                None => (loading_rows(&p), String::new()),
            },
            Some(live) => {
                let sessions = listed(live, &shown);
                let of_project = Shown {
                    filter: LiveFilter::All,
                    ..shown.clone()
                };
                let running = live
                    .sessions
                    .iter()
                    .filter(|s| of_project.takes(s) && is_active(s))
                    .count();
                let subtitle = match running {
                    0 => "No session is running".to_string(),
                    1 => "1 session at work".to_string(),
                    n => format!("{n} sessions at work"),
                };
                if sessions.is_empty() {
                    let text = match filter {
                        LiveFilter::Waiting => "No session waits for you.",
                        LiveFilter::Finished => "Sessions show up here when they are done.",
                        _ if shown.service.is_some() => "Start Codex in this service: the session shows up here.",
                        _ if shown.project.is_some() => "Start Codex in this project: the session shows up here.",
                        _ => "Start Codex in any project: the session shows up here.",
                    };
                    (note("Nothing here", text.into(), &p), subtitle)
                } else {
                    let (active, finished): (Vec<&LiveSession>, Vec<&LiveSession>) =
                        sessions.into_iter().partition(|s| is_active(s));
                    let row = |s: &&LiveSession| {
                        div()
                            .w_full()
                            .px(theme::SM)
                            .child(self.row(s, selected.as_deref() == Some(s.id.as_str()), &p))
                            .into_any_element()
                    };
                    let mut rows: Vec<AnyElement> = Vec::new();
                    for (name, sessions) in [("At work", active), ("Just finished", finished)] {
                        if !sessions.is_empty() {
                            rows.push(parts::list_section(name, &p).into_any_element());
                            rows.extend(sessions.iter().map(row));
                        }
                    }
                    let rows = div()
                        .id("live-list")
                        .size_full()
                        .overflow_y_scroll()
                        .child(v_flex().pb(theme::LG).children(rows))
                        .into_any_element();
                    (rows, subtitle)
                }
            }
        };
        let only = service::chosen(self.state.read(cx)).map(|(_, name)| name);
        v_flex()
            .size_full()
            .child(parts::page_header(
                filter.label(),
                subtitle,
                vec![self.filter_menu(filter)],
                parts::LIST_INSET,
                &p,
            ))
            .children(service::only_line(&self.state, only.as_ref(), &p))
            .child(div().flex_1().min_h_0().child(body))
    }
}

/// Instead of rows.
fn note(title: &'static str, text: SharedString, p: &Palette) -> AnyElement {
    div()
        .size_full()
        .px(theme::XXL)
        .pt(px(64.))
        .child(parts::placeholder(icons::radio(), title, text, None, p))
        .into_any_element()
}

/// The content of Live: the selected session, its header and its conversation as it grows.
pub struct LiveView {
    state: Entity<AppState>,
    data: Entity<LiveData>,
    transcript: Entity<TranscriptView>,
    _subscriptions: Vec<Subscription>,
}

impl LiveView {
    pub fn new(state: Entity<AppState>, data: Entity<LiveData>, cx: &mut Context<Self>) -> Self {
        let transcript = cx.new(|cx| TranscriptView::new(state.clone(), cx));
        let subscriptions = vec![
            cx.observe(&state, |this: &mut Self, _, cx| this.follow(cx)),
            cx.observe(&data, |this, _, cx| this.follow(cx)),
            cx.observe(&transcript, |_, _, cx| cx.notify()),
        ];
        let mut view = Self {
            state,
            data,
            transcript,
            _subscriptions: subscriptions,
        };
        view.follow(cx);
        view
    }

    /// Shows the selected session, or the first that is listed; none while another place is
    /// shown, so it is not polled.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        let (shown, wanted) = Shown::of(state);
        let session = match wanted {
            _ if !state.place.is_live() => None,
            Some(id) => Some(id),
            None => {
                let first = self.data.read(cx).selected(&shown, None);
                first.map(|s| s.id.clone().into())
            }
        };
        let working = session.as_ref().is_some_and(|id: &SharedString| {
            let live = self.data.read(cx).live.as_ref();
            live.is_some_and(|l| l.sessions.iter().any(|s| s.id == id.as_ref() && is_active(s)))
        });
        self.transcript.update(cx, |t, cx| {
            t.show(session, cx);
            t.set_working(working, cx);
        });
        cx.notify();
    }
}

impl Render for LiveView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let (shown, wanted) = Shown::of(self.state.read(cx));
        let data = self.data.read(cx);
        let session = data.selected(&shown, wanted.as_ref()).map(SessionInfo::of_live);
        if session.is_none() && wanted.is_none() {
            return match (&data.live, &data.error) {
                (None, None) => super::transcript::skeleton(),
                (None, Some(error)) => {
                    parts::empty_card(icons::alert(), "Live is not available", error.clone(), None, &p)
                }
                // A narrow window: the list is beside this, and a pick makes room for the session.
                (Some(live), _) if shown.waits && !listed(live, &shown).is_empty() => parts::empty_card(
                    icons::radio(),
                    "Pick a session",
                    "Its conversation appears here as it happens.",
                    None,
                    &p,
                ),
                _ => parts::empty_card(
                    icons::radio(),
                    "No Codex session to show",
                    if shown.service.is_some() {
                        "Start Codex in this service: its conversation appears here as it happens."
                    } else if shown.project.is_some() {
                        "Start Codex in this project: its conversation appears here as it happens."
                    } else {
                        "Start Codex in any project: its conversation appears here as it happens."
                    },
                    None,
                    &p,
                ),
            };
        }
        v_flex()
            .size_full()
            .children(session.map(|s| session_header(&s, &self.state, &p)))
            .child(div().flex_1().min_h_0().bg(p.surface).child(self.transcript.clone()))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn filters_split_the_sessions() {
        let session = |id: &str, status: &str, project: &str| LiveSession {
            id: id.into(),
            status: status.into(),
            project_id: Some(project.into()),
            ..Default::default()
        };
        let live = LiveResponse {
            sessions: vec![
                session("a", session_status::RUNNING, "p1"),
                session("b", session_status::WAITING, "p2"),
                session("c", session_status::DONE, "p2"),
                session("d", session_status::STALLED, "p1"),
            ],
            ..Default::default()
        };
        let ids = |filter, project: Option<&str>| -> Vec<&str> {
            let shown = Shown {
                filter,
                project: project.map(|id| SharedString::from(id.to_string())),
                ..Default::default()
            };
            listed(&live, &shown).iter().map(|s| s.id.as_str()).collect()
        };
        assert_eq!(ids(LiveFilter::All, None), ["a", "b", "c", "d"]);
        assert_eq!(ids(LiveFilter::Running, None), ["a"]);
        assert_eq!(ids(LiveFilter::Waiting, None), ["b", "d"]);
        assert_eq!(ids(LiveFilter::Finished, None), ["c"]);
        // A chosen project lists its own sessions only.
        assert_eq!(ids(LiveFilter::All, Some("p1")), ["a", "d"]);
        assert_eq!(ids(LiveFilter::Waiting, Some("p1")), ["d"]);
        assert_eq!(ids(LiveFilter::All, Some("p9")), Vec::<&str>::new());
    }

    #[test]
    fn a_narrowed_project_lists_the_live_sessions_of_its_service() {
        let session = |id: &str, service: &str| LiveSession {
            id: id.into(),
            status: session_status::RUNNING.into(),
            project_id: Some("p1".into()),
            service: service.into(),
            ..Default::default()
        };
        let live = LiveResponse {
            sessions: vec![session("a", "apps/api"), session("b", "apps/web"), session("c", "")],
            ..Default::default()
        };
        let ids = |service: Option<&str>| -> Vec<&str> {
            let shown = Shown {
                project: Some("p1".into()),
                service: service.map(str::to_string),
                ..Default::default()
            };
            listed(&live, &shown).iter().map(|s| s.id.as_str()).collect()
        };
        assert_eq!(ids(None), ["a", "b", "c"]);
        assert_eq!(ids(Some("apps/web")), ["b"]);
        assert_eq!(ids(Some("packages/ui")), Vec::<&str>::new());
    }

    #[test]
    fn a_narrow_window_shows_a_live_session_only_once_it_is_picked() {
        let session = |id: &str| LiveSession {
            id: id.into(),
            status: session_status::RUNNING.into(),
            ..Default::default()
        };
        let live = LiveResponse {
            sessions: vec![session("a"), session("b")],
            ..Default::default()
        };
        let shown = |waits| Shown {
            waits,
            ..Default::default()
        };
        let id = |shown: &Shown, wanted: Option<&str>| {
            let wanted = wanted.map(|id| SharedString::from(id.to_string()));
            selected_in(&live, shown, wanted.as_ref()).map(|s| s.id.as_str())
        };
        // With room for the list and the conversation, the first one is shown at once.
        assert_eq!(id(&shown(false), None), Some("a"));
        assert_eq!(id(&shown(false), Some("b")), Some("b"));
        // A narrow window: the list alone, until one is picked.
        assert_eq!(id(&shown(true), None), None);
        assert_eq!(id(&shown(true), Some("b")), Some("b"));
        assert_eq!(id(&shown(true), Some("gone")), None);
    }

    #[test]
    fn live_is_asked_for_each_second_and_for_the_dashboard_every_three() {
        assert_eq!(every(true, false), Some(Duration::from_secs(1)));
        assert_eq!(every(true, true), Some(Duration::from_secs(1)));
        assert_eq!(every(false, true), Some(Duration::from_secs(3)));
        assert_eq!(every(false, false), None);
    }
}
