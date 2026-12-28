//! The dialog a context is written in: a name, its text (a requirement, a decision, a pasted
//! transcript) and, if it belongs to one, a branch.

use std::collections::HashMap;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    App, AppContext as _, AsyncApp, Context, Entity, Global, IntoElement, ParentElement as _, Render, SharedString,
    Styled as _, Window, div, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::dialog::DialogId;
use gpui_component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_component::{Disableable as _, WindowExt as _, h_flex, v_flex};
use serde_json::json;

use super::BoardData;
use crate::api::board::BoardContext;
use crate::theme;
use crate::ui::overlay::{self, Width};

/// The button that deletes a context says what it deletes. It only asks: the question has the
/// button that deletes ([`delete_question`]).
const DELETE: &str = "Delete context";

/// The question before a context is deleted: the small dialog of the app, whose red button
/// says what goes and is pressed by a click on it alone, not by Return and not by the second
/// click of a double click on "Delete context" (that button is under the question by then).
/// `name`: the name of the context as it is saved.
fn delete_question(name: &str) -> overlay::Question {
    let question = overlay::Question::new("Delete this context?")
        .text("It is taken out of every issue that links it. This cannot be undone.")
        .deletes(DELETE);
    match name.trim() {
        "" => question,
        name => question.about(name.to_string()),
    }
}

/// What stands in the fields.
#[derive(Debug, Clone, Default, PartialEq)]
struct Words {
    title: String,
    body: String,
    branch: String,
}

/// What was typed for a context and not saved, by its project and its id (`None`: a new one). The app has
/// it, as the dialog goes when it is closed, and with the window.
#[derive(Default)]
struct Written(HashMap<(String, Option<String>), Words>);

impl Global for Written {}

impl Written {
    /// The words of the context itself are not kept.
    fn keep(&mut self, at: (String, Option<String>), words: Words, saved: &Words) {
        if words == *saved {
            self.0.remove(&at);
        } else {
            self.0.insert(at, words);
        }
    }
}

/// The fields of a context.
struct ContextForm {
    data: Entity<BoardData>,
    project: String,
    id: Option<String>,
    title: Entity<InputState>,
    body: Entity<TextareaState>,
    branch: Entity<InputState>,
    /// What the context says without what was typed here.
    saved: Words,
    /// It began with what was typed before and not saved.
    waited: bool,
    /// Save was pressed. It stays so while the dialog closes; only a failure ends it.
    sent: bool,
    /// Why the last try failed.
    error: Option<SharedString>,
    dialog: Option<DialogId>,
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
    let dialog = overlay::open(title, Width::Large, &form, window, cx);
    form.update(cx, |form, cx| {
        form.dialog = Some(dialog);
        form.title.update(cx, |input, cx| input.focus(window, cx));
    });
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
            cx.subscribe_in(field, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.save(window, cx);
                }
            })
            .detach();
        }
        cx.observe(&body, |_, _, cx| cx.notify()).detach();
        cx.observe_self(Self::keep).detach();
        let mut form = Self {
            data,
            project,
            id: context.is_some().then_some(id),
            title,
            body,
            branch,
            saved: Words::default(),
            waited: false,
            sent: false,
            error: None,
            dialog: None,
        };
        form.saved = form.words(cx);
        let written = cx.default_global::<Written>().0.get(&form.at()).cloned();
        if let Some(words) = written {
            form.waited = true;
            form.title
                .update(cx, |input, cx| input.set_value(words.title, window, cx));
            form.body
                .update(cx, |input, cx| input.set_value(words.body, window, cx));
            form.branch
                .update(cx, |input, cx| input.set_value(words.branch, window, cx));
        }
        form
    }

    fn at(&self) -> (String, Option<String>) {
        (self.project.clone(), self.id.clone())
    }

    fn words(&self, cx: &App) -> Words {
        Words {
            title: self.title.read(cx).value().to_string(),
            body: self.body.read(cx).value().to_string(),
            branch: self.branch.read(cx).value().to_string(),
        }
    }

    /// Leaves what is typed with the app. What was sent is there already, until it is saved.
    fn keep(&mut self, cx: &mut Context<Self>) {
        if !self.sent {
            let (at, words) = (self.at(), self.words(cx));
            cx.default_global::<Written>().keep(at, words, &self.saved);
        }
    }

    /// Throws away what was typed.
    fn forget(&mut self, cx: &mut Context<Self>) {
        self.saved = self.words(cx);
        self.keep(cx);
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Words { title, body, branch } = self.words(cx);
        let (title, branch) = (title.trim(), branch.trim());
        if title.is_empty() || self.sent {
            return;
        }
        let fields = json!({
            "project_id": self.project,
            "title": title,
            "body": body,
            "branch": (!branch.is_empty()).then_some(branch),
        });
        (self.sent, self.error) = (true, None);
        cx.notify();
        let (data, id, at) = (self.data.clone(), self.id.clone(), self.at());
        let told = data.update(cx, |data, cx| data.save_context(id.as_deref(), fields, cx));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(saved) = told.await else { return };
            if saved.is_ok() {
                AsyncApp::update(cx, |cx| cx.default_global::<Written>().0.remove(&at));
            }
            let shown = this.update_in(cx, |this, window, cx| {
                this.saved(saved.clone(), window, cx);
                window.has_active_dialog(cx)
            });
            // The dialog was closed meanwhile.
            if let (Err(why), Err(_) | Ok(false)) = (saved, shown) {
                data.update(cx, |data, cx| data.say(why, cx));
            }
        })
        .detach();
    }

    /// Closes the dialog, or keeps the text in it and shows why.
    fn saved(&mut self, saved: Result<(), String>, window: &mut Window, cx: &mut Context<Self>) {
        match saved {
            Ok(()) => {
                if let Some(dialog) = self.dialog {
                    window.close_dialog_by_id(dialog, cx);
                }
            }
            Err(why) => (self.sent, self.error) = (false, Some(why.into())),
        }
        cx.notify();
    }

    /// Asks before the context is deleted. Only the red button of the question deletes it;
    /// then what was typed here is thrown away and this dialog closes too.
    fn delete(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else { return };
        let (form, data) = (cx.entity().downgrade(), self.data.clone());
        delete_question(&self.saved.title).ask(window, cx, move |window, cx| {
            data.update(cx, |data, cx| data.delete_context(&id, cx));
            form.update(cx, |form, cx| {
                form.forget(cx);
                if let Some(dialog) = form.dialog {
                    window.close_dialog_by_id(dialog, cx);
                }
            })
            .ok();
        });
    }
}

impl Render for ContextForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let small = |color| div().text_size(theme::CAPTION).text_color(color);
        let empty = self.title.read(cx).value().trim().is_empty();
        let body = v_flex()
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
            .children(match &self.error {
                Some(error) => Some(small(p.bad).child(error.clone())),
                None if self.waited => Some(small(p.dim).child("This was not saved yet. Cancel throws it away.")),
                None => None,
            });
        // The button that deletes stands apart, at the left. It opens the question.
        let foot = overlay::foot()
            .when(self.id.is_some(), |s| {
                s.child(
                    overlay::button("context-delete", DELETE)
                        .ghost()
                        .text_color(p.bad)
                        .on_click(cx.listener(|this, _, window, cx| this.delete(window, cx))),
                )
            })
            .child(overlay::gap())
            .child(
                overlay::cancel("context-cancel", self.sent).on_click(cx.listener(|this, _, window, cx| {
                    if !this.sent {
                        this.forget(cx);
                    }
                    window.close_dialog(cx);
                })),
            )
            .child(
                overlay::button("context-save", "Save")
                    .primary()
                    .loading(self.sent)
                    .disabled(empty || self.sent)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            );
        overlay::inside(body, foot, window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_context_is_deleted_only_through_the_question() {
        let question = delete_question(" Retry rules ");
        assert!(
            !question.return_confirms(),
            "the button deletes: Return does not press it"
        );
        // It says what goes, in the words of the button that opened it, and names the context.
        let said = format!("{question:?}");
        for words in [
            "Delete this context?",
            "It is taken out of every issue that links it. This cannot be undone.",
            "\"Delete context\"",
            "\"Retry rules\"",
            "deletes: true",
        ] {
            assert!(said.contains(words), "{words}: {said}");
        }
        // A context without a name is asked about without one.
        assert!(format!("{:?}", delete_question("")).contains("about: None"));
    }

    #[test]
    fn what_was_typed_for_a_context_waits_for_it() {
        let words = |body: &str| Words {
            title: "Retry rules".into(),
            body: body.into(),
            branch: String::new(),
        };
        let (new, old) = (("p1".to_string(), None), ("p1".to_string(), Some("c1".to_string())));
        let saved = words("Three times.");
        let mut written = Written::default();
        written.keep(old.clone(), saved.clone(), &saved);
        assert!(written.0.is_empty(), "nobody typed it");
        written.keep(old.clone(), words("Four times."), &saved);
        assert_eq!(written.0.get(&old), Some(&words("Four times.")));
        assert_eq!(written.0.get(&new), None, "of another context");
        written.keep(old, saved.clone(), &saved);
        assert!(written.0.is_empty(), "it is as it was");
    }
}
