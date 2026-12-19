//! What the Projects section shows beside its list: the session that is read, the project when no
//! session is open, or a hint.

use gpui::{
    AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, Styled as _, Subscription, Window, div,
};
use gpui_component::v_flex;

use super::ProjectView;
use super::data::ProjectData;
use super::style;
use crate::state::{AppState, Section};
use crate::theme;
use crate::ui::reader::{SessionInfo, session_header};
use crate::ui::transcript::TranscriptView;
use crate::ui::{icons, parts};

/// The Projects section.
pub struct ProjectPage {
    state: Entity<AppState>,
    data: Entity<ProjectData>,
    project: Entity<ProjectView>,
    transcript: Entity<TranscriptView>,
    _subscriptions: Vec<Subscription>,
}

impl ProjectPage {
    pub fn new(
        state: Entity<AppState>,
        data: Entity<ProjectData>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let project = cx.new(|cx| ProjectView::new(state.clone(), data.clone(), window, cx));
        let transcript = cx.new(|cx| TranscriptView::new(state.clone(), cx));
        let subscriptions = vec![
            cx.observe(&state, |this: &mut Self, _, cx| this.follow(cx)),
            cx.observe(&data, |this: &mut Self, _, cx| this.follow(cx)),
        ];
        let mut page = Self {
            state,
            data,
            project,
            transcript,
            _subscriptions: subscriptions,
        };
        page.follow(cx);
        page
    }

    /// Shows the selected session; none while another section is shown, so it is not polled.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let place = &self.state.read(cx).place;
        let session = place.session.clone().filter(|_| place.section == Section::Projects);
        let working = session.as_ref().is_some_and(|id| {
            let data = self.data.read(cx);
            data.session(id).is_some_and(|s| style::is_live_status(&s.status))
        });
        self.transcript.update(cx, |t, cx| {
            t.show(session, cx);
            t.set_working(working, cx);
        });
        cx.notify();
    }
}

impl Render for ProjectPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let state = self.state.read(cx);
        let Some(id) = state.place.session.clone() else {
            if state.place.project.is_some() {
                return self.project.clone().into_any_element();
            }
            return parts::empty_card(
                icons::messages(),
                "Pick a session",
                "Its conversation with Codex opens here. A project in the sidebar shows its worktrees, branches and \
                 changes.",
                None,
                &p,
            );
        };
        let project = state
            .current_project()
            .map(|p| (p.id.clone().into(), p.name.clone().into()));
        let info = self
            .data
            .read(cx)
            .session(&id)
            .map(|s| SessionInfo::of_session(s, project));
        v_flex()
            .size_full()
            .children(info.map(|info| session_header(&info, &self.state, &p)))
            .child(div().flex_1().min_h_0().bg(p.surface).child(self.transcript.clone()))
            .into_any_element()
    }
}
