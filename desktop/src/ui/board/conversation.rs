//! The right side of an issue's page: its header, the conversation, and the box a run is started
//! from, with the model that will do it.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, Context, FontWeight, IntoElement as _, ParentElement as _, Styled as _, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::Input;
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};

use super::issue::IssueView;
use crate::api::board::{Issue, Routes};
use crate::theme::{self, Palette};
use crate::ui::chat::{busy_dots, column};
use crate::ui::projects::style;
use crate::ui::providers::{Auto, Picker, blocked};
use crate::ui::{composer, icons, parts, reader, widgets};

/// Why nothing can run on this issue; `None` when at least one button works.
fn nothing_runs(routes: &Routes) -> Option<String> {
    let all = [&routes.discuss, &routes.plan, &routes.work];
    let all: Option<Vec<&String>> = all.into_iter().map(|route| route.error.as_ref()).collect();
    Some(all?.first()?.replace('`', ""))
}

/// What the buttons may change.
fn may_change(issue: &Issue) -> String {
    if nothing_runs(&issue.routes).is_none()
        && let Some(error) = &issue.routes.work.error
    {
        return format!("Read only. {}", error.replace('`', ""));
    }
    match issue.worktree.as_deref() {
        Some(folder) => format!("Ask: read only. Work: can edit files in {}", style::base_name(folder)),
        None => "Read only until you start the work".into(),
    }
}

impl IssueView {
    /// Starts a run with what is in the message box.
    pub(super) fn send(&mut self, mode: &'static str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(issue) = self.issue(cx).cloned() else { return };
        let message = composer::text(&self.message, cx);
        let route = issue.routes.of(mode);
        if issue.is_running() || route.error.is_some() || (mode == "discuss" && message.is_empty()) {
            return;
        }
        self.leave(cx);
        composer::clear(&self.message, window, cx);
        self.data.update(cx, |data, cx| data.run(&issue.id, mode, message, cx));
        self.talk.update(cx, |talk, cx| talk.follow_end(cx));
    }

    fn header(&self, issue: &Issue, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let mut lead = vec![
            icons::kanban().size(px(15.)).flex_none().into_any_element(),
            div()
                .flex_none()
                .child(format!("Issue #{}", issue.number))
                .into_any_element(),
        ];
        if let Some(project) = self.state.read(cx).project(&issue.project_id) {
            let (id, name) = (project.id.clone().into(), project.name.clone().into());
            lead.push(reader::project_badge(id, name, &self.state, p));
        }
        if let Some(branch) = issue.branch.clone().filter(|b| !b.is_empty()) {
            lead.push(reader::branch(branch));
        }
        // The component's own line is too low for a title: it cuts the lower part of y and g.
        let title = div()
            .flex_1()
            .min_w_0()
            .font_weight(FontWeight::SEMIBOLD)
            .child(
                Input::new(&self.title)
                    .appearance(false)
                    .px_0()
                    .line_height(px(28.))
                    .text_size(theme::TITLE),
            )
            .into_any_element();
        let mut meta = Vec::new();
        if issue.created_at > 0 {
            let mut dates = format!("Created {}", widgets::when_long(issue.created_at));
            if issue.updated_at > issue.created_at {
                dates = format!("{dates} · Updated {}", widgets::when_long(issue.updated_at));
            }
            meta.push(reader::fact("issue-dates", icons::calendar(), dates));
        }
        parts::ReaderHeader {
            id: "issue-header",
            lead,
            actions: Vec::new(),
            title,
            meta,
        }
        .build(p)
        .into_any_element()
    }

    /// The model of this issue, for every kind of work on it.
    fn picker(&self, issue: &Issue, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let (data, id, routes) = (self.data.clone(), issue.id.clone(), &issue.routes);
        Picker {
            id: "issue-model".into(),
            providers: self.providers.read(cx).list(),
            works: &["discuss", "plan", "work"],
            chosen: issue.pick.as_ref(),
            auto: Some(match issue.pick {
                Some(_) => Auto::by_rules(),
                None => Auto::of(&[
                    ("Ask", &routes.discuss),
                    ("Make plan", &routes.plan),
                    ("Start work", &routes.work),
                ]),
            }),
            anchor: Anchor::BottomLeft,
        }
        .build(p, move |pick, _, cx| {
            data.update(cx, |data, cx| data.choose(&id, pick, cx))
        })
    }

    /// What the model does now, or why it stopped.
    fn status(&self, issue: &Issue, p: &Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let row = h_flex().pb(theme::SM).gap(theme::SM).text_size(theme::LABEL);
        let row = if issue.is_running() {
            let doing = match (issue.run.last.as_str(), issue.run.mode.as_deref()) {
                ("", Some("plan")) => "Making a plan",
                ("", Some("work")) => "Working",
                ("", _) => "Thinking",
                (last, _) => last,
            };
            let seconds = widgets::unix_now() - issue.run.started_at;
            let time = (issue.run.started_at > 0 && seconds > 0).then(|| style::duration(seconds * 1000));
            row.text_color(p.dim)
                .child(busy_dots("issue-busy", p))
                .child(div().min_w_0().truncate().child(doing.to_string()))
                .children(time.map(|t| div().flex_none().child(t)))
        } else {
            let error = issue.run.error.as_deref()?;
            if self.talk.read(cx).ends_with_error() {
                return None;
            }
            row.text_color(p.bad)
                .child(div().min_w_0().child(widgets::readable_error(error)))
        };
        Some(column(row).into_any_element())
    }

    pub(super) fn conversation(&self, issue: &Issue, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let empty = composer::text(&self.message, cx).is_empty();
        let nothing = nothing_runs(&issue.routes);
        let button = |id: &'static str, label: &'static str, mode: &'static str, off: bool| {
            let route = issue.routes.of(mode);
            let what = Auto::of(&[(label, route)]).why.join("\n");
            Button::new(id)
                .label(label)
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .disabled(off || route.error.is_some())
                .when(!what.is_empty(), |b| b.tooltip(widgets::folded(&what)))
                .map(|b| match mode {
                    "work" => b.primary(),
                    "discuss" => b.ghost(),
                    _ => b,
                })
                .on_click(cx.listener(move |this, _, window, cx| this.send(mode, window, cx)))
                .into_any_element()
        };
        let actions: Vec<AnyElement> = if issue.is_running() {
            let (data, id) = (self.data.clone(), issue.id.clone());
            let stop = composer::stop_button("issue-stop", move |cx| data.update(cx, |data, cx| data.stop(&id, cx)));
            vec![stop.into_any_element()]
        } else {
            let work = if issue.worktree.is_some() {
                "Continue work"
            } else {
                "Start work"
            };
            vec![
                button("issue-ask", "Ask", "discuss", empty),
                button("issue-make-plan", "Make plan", "plan", false),
                button("issue-work", work, "work", false),
            ]
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(p.surface)
            .child(self.header(issue, p, cx))
            .child(div().flex_1().min_h_0().child(self.talk.clone()))
            .children(self.status(issue, p, cx))
            .children(nothing.map(|why| {
                column(
                    div()
                        .pb(theme::SM)
                        .child(blocked("issue-providers", why, &self.state, p)),
                )
            }))
            .child(composer::composer(
                &self.message,
                Some(may_change(issue).into()),
                vec![self.picker(issue, p, cx)],
                actions,
                p,
            ))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_composer_says_what_may_change_and_what_is_missing() {
        let mut issue = Issue::default();
        assert_eq!(nothing_runs(&issue.routes), None, "an older daemon says nothing");
        assert_eq!(may_change(&issue), "Read only until you start the work");
        issue.worktree = Some("/src/repo-a-fix".into());
        assert_eq!(may_change(&issue), "Ask: read only. Work: can edit files in repo-a-fix");

        issue.routes.work.error = Some("OpenAI API cannot change files. Choose another model.".into());
        assert_eq!(nothing_runs(&issue.routes), None);
        assert_eq!(
            may_change(&issue),
            "Read only. OpenAI API cannot change files. Choose another model."
        );

        let error = Some("Codex is not signed in. Run `codex login` in Terminal.".to_string());
        issue.routes.discuss.error = error.clone();
        issue.routes.plan.error = error;
        assert_eq!(
            nothing_runs(&issue.routes).as_deref(),
            Some("Codex is not signed in. Run codex login in Terminal.")
        );
        assert_eq!(may_change(&issue), "Ask: read only. Work: can edit files in repo-a-fix");
    }
}
