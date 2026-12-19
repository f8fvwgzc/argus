//! Live: the Codex sessions that run, wait or just finished, in every project, and the transcript
//! of the selected one as it grows.
//!
//! [`LiveData`] asks `GET live` every second while Live is shown in a visible window, and every
//! three seconds for the list on the Overview. The shell draws [`LiveListView`] as the list column
//! and [`LiveView`] beside it; both read the same data.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    AnyElement, AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _, Render,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task, Window, div, px,
};
use gpui_component::v_flex;

use super::projects::data::{Fetch, fetch};
use super::projects::sessions::{loading_rows, session_title, state_and_time};
use super::projects::style;
use super::reader::{SessionInfo, session_header};
use super::transcript::TranscriptView;
use super::{icons, parts, widgets};
use crate::api::projects::{LiveResponse, LiveSession, live_path, session_status};
use crate::state::{AppState, LiveFilter, Section};
use crate::theme::{self, Palette};

/// How often the sessions are asked for while `section` is shown; `None`: not at all.
fn every(section: Section) -> Option<Duration> {
    match section {
        Section::Live => Some(Duration::from_secs(1)),
        Section::Overview => Some(Duration::from_secs(3)),
        _ => None,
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
            state.main_window_visible.then(|| every(state.place.section)).flatten()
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

    /// The selected session, or the first one of the filter while none is selected.
    pub fn selected<'a>(&'a self, filter: LiveFilter, wanted: Option<&SharedString>) -> Option<&'a LiveSession> {
        let live = self.live.as_ref()?;
        match wanted {
            Some(id) => live.sessions.iter().find(|s| s.id == id.as_ref()),
            None => listed(live, filter).first().copied(),
        }
    }
}

fn is_active(session: &LiveSession) -> bool {
    matches!(
        session.status.as_str(),
        session_status::RUNNING | session_status::WAITING | session_status::STALLED
    )
}

/// The sessions a filter shows.
fn listed(live: &LiveResponse, filter: LiveFilter) -> Vec<&LiveSession> {
    live.sessions.iter().filter(|s| filter.takes(&s.status)).collect()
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
}

impl Render for LiveListView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let place = &self.state.read(cx).place;
        let (filter, wanted) = (place.live_filter, place.live.clone());
        let data = self.data.read(cx);
        let selected = data.selected(filter, wanted.as_ref()).map(|s| s.id.clone());
        let (body, subtitle) = match &data.live {
            None => match &data.error {
                Some(error) => (note("Live is not available", error.clone(), &p), String::new()),
                None => (loading_rows(&p), String::new()),
            },
            Some(live) => {
                let sessions = listed(live, filter);
                let running = live.sessions.iter().filter(|s| is_active(s)).count();
                let subtitle = match running {
                    0 => "No session is running".to_string(),
                    1 => "1 session at work".to_string(),
                    n => format!("{n} sessions at work"),
                };
                if sessions.is_empty() {
                    let text = match filter {
                        LiveFilter::Waiting => "No session waits for you.",
                        LiveFilter::Finished => "Sessions show up here when they are done.",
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
        v_flex()
            .size_full()
            .child(parts::page_header(
                filter.label(),
                subtitle,
                Vec::new(),
                parts::LIST_INSET,
                &p,
            ))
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

    fn follow(&mut self, cx: &mut Context<Self>) {
        let place = &self.state.read(cx).place;
        let (filter, wanted) = (place.live_filter, place.live.clone());
        let session = match wanted {
            Some(id) => Some(id),
            None => {
                let first = self.data.read(cx).selected(filter, None);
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
        let place = &self.state.read(cx).place;
        let (filter, wanted) = (place.live_filter, place.live.clone());
        let data = self.data.read(cx);
        let session = data.selected(filter, wanted.as_ref()).map(SessionInfo::of_live);
        if session.is_none() && wanted.is_none() {
            return match (&data.live, &data.error) {
                (None, None) => super::transcript::skeleton(),
                (None, Some(error)) => {
                    parts::empty_card(icons::alert(), "Live is not available", error.clone(), None, &p)
                }
                _ => parts::empty_card(
                    icons::radio(),
                    "No Codex session to show",
                    "Start Codex in any project: its conversation appears here as it happens.",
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
        let session = |id: &str, status: &str| LiveSession {
            id: id.into(),
            status: status.into(),
            ..Default::default()
        };
        let live = LiveResponse {
            sessions: vec![
                session("a", session_status::RUNNING),
                session("b", session_status::WAITING),
                session("c", session_status::DONE),
                session("d", session_status::STALLED),
            ],
            ..Default::default()
        };
        let ids = |filter| -> Vec<&str> { listed(&live, filter).iter().map(|s| s.id.as_str()).collect() };
        assert_eq!(ids(LiveFilter::All), ["a", "b", "c", "d"]);
        assert_eq!(ids(LiveFilter::Running), ["a"]);
        assert_eq!(ids(LiveFilter::Waiting), ["b", "d"]);
        assert_eq!(ids(LiveFilter::Finished), ["c"]);
    }
}
