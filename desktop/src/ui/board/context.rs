//! The dialog a context is written in: a name, its text (a requirement, a decision, a pasted
//! transcript) and, if it belongs to one, a branch.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, Context, Entity, IntoElement, ParentElement as _, Render, SharedString, Styled as _, Window,
    div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputState, Textarea, TextareaState};
use gpui_component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};
use serde_json::json;

use super::BoardData;
use crate::api::board::BoardContext;
use crate::theme;

/// The fields of a context.
struct ContextForm {
    data: Entity<BoardData>,
    project: String,
    id: Option<String>,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    branch: Entity<InputState>,
    /// Delete was clicked once.
    sure: bool,
}

/// Opens the dialog for a new context of `project`, or for `context`.
pub fn open(
    data: &Entity<BoardData>,
    project: &str,
    context: Option<&BoardContext>,
    window: &mut Window,
    cx: &mut App,
) {
    let (data, project, context) = (data.clone(), project.to_string(), context.cloned());
    let title = if context.is_some() { "Context" } else { "New context" };
    let form = cx.new(|cx| ContextForm::new(data, project, context, window, cx));
    let focus = form.read(cx).title.clone();
    window.open_dialog(cx, move |dialog, _, _| {
        let form = form.clone();
        dialog
            .title(title)
            .w(px(640.))
            .content(move |content, _, _| content.child(form.clone()))
    });
    focus.update(cx, |input, cx| input.focus(window, cx));
}

impl ContextForm {
    fn new(
        data: Entity<BoardData>,
        project: String,
        context: Option<BoardContext>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let BoardContext {
            id,
            title,
            body,
            branch,
            ..
        } = context.clone().unwrap_or_default();
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Name").default_value(title));
        let body = cx.new(|cx| {
            TextareaState::new(window, cx)
                .placeholder("Paste or write it here. The model reads it with every issue that links it.")
                .default_value(body)
        });
        let branch = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Optional, for example main")
                .default_value(branch.unwrap_or_default())
        });
        for field in [&title, &branch] {
            cx.observe(field, |_, _, cx| cx.notify()).detach();
        }
        Self {
            data,
            project,
            id: context.is_some().then_some(id),
            title,
            body,
            branch,
            sure: false,
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.title.read(cx).value().trim().to_string();
        if title.is_empty() {
            return;
        }
        let branch = self.branch.read(cx).value().trim().to_string();
        let fields = json!({
            "project_id": self.project,
            "title": title,
            "body": self.body.read(cx).value().to_string(),
            "branch": (!branch.is_empty()).then_some(branch),
        });
        let id = self.id.clone();
        self.data
            .update(cx, |data, cx| data.save_context(id.as_deref(), fields, cx));
        window.close_dialog(cx);
    }

    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.sure {
            self.sure = true;
            cx.notify();
            return;
        }
        if let Some(id) = self.id.clone() {
            self.data.update(cx, |data, cx| data.delete_context(&id, cx));
        }
        window.close_dialog(cx);
    }
}

impl Render for ContextForm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let empty = self.title.read(cx).value().trim().is_empty();
        let delete: SharedString = if self.sure { "Really delete" } else { "Delete" }.into();
        v_flex()
            .gap(theme::MD)
            .child(Input::new(&self.title))
            .child(Textarea::new(&self.body).h(px(300.)))
            .child(
                h_flex()
                    .gap(theme::MD)
                    .child(
                        div()
                            .flex_none()
                            .text_size(theme::CAPTION)
                            .text_color(p.dim)
                            .child("Branch"),
                    )
                    .child(div().flex_1().child(Input::new(&self.branch))),
            )
            .child(
                h_flex()
                    .pt(theme::XS)
                    .gap(theme::SM)
                    .when(self.id.is_some(), |s| {
                        s.child(
                            Button::new("context-delete")
                                .label(delete)
                                .ghost()
                                .small()
                                .rounded(theme::RADIUS_BUTTON)
                                .text_color(p.bad)
                                .on_click(cx.listener(|this, _, window, cx| this.delete(window, cx))),
                        )
                    })
                    .child(div().flex_1())
                    .child(
                        Button::new("context-cancel")
                            .label("Cancel")
                            .small()
                            .rounded(theme::RADIUS_BUTTON)
                            .on_click(|_, window, cx| window.close_dialog(cx)),
                    )
                    .child(
                        Button::new("context-save")
                            .label("Save")
                            .primary()
                            .small()
                            .rounded(theme::RADIUS_BUTTON)
                            .disabled(empty)
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    ),
            )
    }
}
