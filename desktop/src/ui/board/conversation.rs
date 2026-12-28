//! The conversation of an issue's page with the box a run is started from, and the model that
//! will do it. While the issue is planned the box offers "Ask" and "Make plan" (the work starts
//! with "Start" in the header); once it is worked on, "Continue work" too.

use gpui::prelude::FluentBuilder as _;
use gpui::{Anchor, AnyElement, Context, IntoElement as _, ParentElement as _, Pixels, Styled as _, Window, div, px};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};

use super::issue::IssueView;
use crate::api::board::{Issue, Routes};
use crate::theme::{self, Palette};
use crate::ui::chat::{busy_dots, column};
use crate::ui::projects::style;
use crate::ui::providers::{Auto, Picker, blocked};
use crate::ui::{composer, widgets};

/// Why nothing can run on this issue; `None` when at least one button works.
fn nothing_runs(routes: &Routes) -> Option<String> {
    let all = [&routes.discuss, &routes.plan, &routes.work];
    let all: Option<Vec<&String>> = all.into_iter().map(|route| route.error.as_ref()).collect();
    Some(all?.first()?.replace('`', ""))
}

/// The name of the button that starts the work, or goes on with it.
fn work_name(issue: &Issue) -> &'static str {
    if issue.has_worktree() { "Continue work" } else { "Start" }
}

/// What the Enter key in the message box starts: a question that only reads, or the work when
/// a link of the panel filled the box with a request to change files ("Ask Codex to fix the
/// conflicts", "Ask Codex to fix the findings") and there is a worktree to change them in.
pub(super) fn enter_mode(for_work: bool, has_worktree: bool) -> &'static str {
    if for_work && has_worktree { "work" } else { "discuss" }
}

/// What the buttons may change, and what Enter sends when it is not a question.
fn may_change(issue: &Issue, for_work: bool) -> String {
    if nothing_runs(&issue.routes).is_none()
        && let Some(error) = &issue.routes.work.error
    {
        return format!("Read only. {}", error.replace('`', ""));
    }
    match issue.worktree.as_deref() {
        Some(folder) if for_work => format!(
            "Enter sends this as work: it can edit files in {}",
            style::base_name(folder)
        ),
        Some(folder) => format!("Ask: read only. Work: can edit files in {}", style::base_name(folder)),
        // A finished issue waits for no first start: what can be done here reads only.
        None if !issue.is_open() => "Read only".into(),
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
        self.for_work = false;
        self.data.update(cx, |data, cx| data.run(&issue.id, mode, message, cx));
        self.talk.update(cx, |talk, cx| talk.follow_end(cx));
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
                    (work_name(issue), &routes.work),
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

    /// What was said, what the model does now, and the message box. The whole page of an issue
    /// that is worked on; under the header of one that is planned. `foot_room`: what the foot
    /// (all but what was said) keeps free at its right for the open panel
    /// ([`super::panel::foot_room`]).
    pub(super) fn conversation(
        &self,
        issue: &Issue,
        foot_room: Pixels,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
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
            let mut buttons = vec![
                button("issue-ask", "Ask", "discuss", empty),
                button("issue-make-plan", "Make plan", "plan", false),
            ];
            // The work of an issue that is planned starts with "Start" in the header.
            if issue.has_worktree() {
                buttons.push(button("issue-work", work_name(issue), "work", false));
            }
            buttons
        };
        let foot = v_flex()
            .flex_1()
            .min_w_0()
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
                Some(may_change(issue, self.for_work && !empty).into()),
                vec![self.picker(issue, p, cx)],
                actions,
                p,
            ));
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(div().flex_1().min_h_0().child(self.talk.clone()))
            // The open panel may lie over what was said, never over the box and its buttons.
            .child(
                h_flex()
                    .flex_none()
                    .w_full()
                    .items_start()
                    .child(foot)
                    .when(foot_room > px(0.), |row| row.child(div().flex_none().w(foot_room))),
            )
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
        assert_eq!(may_change(&issue, false), "Read only until you start the work");
        // Done or canceled without a folder: nothing is waited for.
        for status in ["done", "canceled"] {
            issue.status = status.into();
            assert_eq!(may_change(&issue, false), "Read only");
        }
        issue.status = "todo".into();
        issue.worktree = Some("/src/repo-a-fix".into());
        assert_eq!(
            may_change(&issue, false),
            "Ask: read only. Work: can edit files in repo-a-fix"
        );
        // A link of the panel filled the box: Enter is work then, and the line says so.
        assert_eq!(
            may_change(&issue, true),
            "Enter sends this as work: it can edit files in repo-a-fix"
        );
        assert_eq!(enter_mode(true, true), "work");
        assert_eq!(enter_mode(false, true), "discuss", "what the user typed is a question");
        assert_eq!(enter_mode(true, false), "discuss", "no worktree, nothing to change");

        issue.routes.work.error = Some("OpenAI API cannot change files. Choose another model.".into());
        assert_eq!(nothing_runs(&issue.routes), None);
        assert_eq!(
            may_change(&issue, false),
            "Read only. OpenAI API cannot change files. Choose another model."
        );

        let error = Some("Codex is not signed in. Run `codex login` in Terminal.".to_string());
        issue.routes.discuss.error = error.clone();
        issue.routes.plan.error = error;
        assert_eq!(
            nothing_runs(&issue.routes).as_deref(),
            Some("Codex is not signed in. Run codex login in Terminal.")
        );
        assert_eq!(
            may_change(&issue, false),
            "Ask: read only. Work: can edit files in repo-a-fix"
        );
    }
}
