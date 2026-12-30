//! Small forms: another name for a workspace (its admin) or for one of its repositories, and
//! letting somebody in (the admin).
//!
//! ```text
//!  Admit to cart-demo
//!  Tomo · 192.168.1.31
//!  d09b 5f37 a2e8 4c16 …
//!  ( ) Viewer        Reads the chat and sees who works on what.
//!  (x) Participant   Also writes, asks agents and works in the branches.
//!  Refuse                                    Cancel  Admit
//! ```

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Window, div,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::dialog::DialogId;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Disableable as _, WindowExt as _, h_flex, v_flex};

use super::calls;
use super::data::TeamData;
use super::dialogs::{field, fingerprint_box, label, plain, plain_refusal, quiet, refused};
use super::form_parts::one_of;
use crate::api::team::{self, JoinRequest};
use crate::theme::{self, Palette};
use crate::ui::overlay::{self, Width};
use crate::ui::widgets::Tone;

/// Who a new name of a workspace is for, under the field.
pub const RENAME_NOTE: &str = "Every member sees the new name.";
/// What the admin should do before admitting.
pub const ADMIT_NOTE: &str = "The name is what they typed: it proves nothing. Compare the fingerprint with the one \
                              their Argus shows while it waits, then admit.";
/// The two roles somebody can be let in with: its name and what it may do.
pub const ROLES: [(&str, &str, &str); 2] = [
    (team::VIEWER, "Viewer", "Reads the chat and sees who works on what."),
    (
        team::PARTICIPANT,
        "Participant",
        "Also writes, asks agents and works in the branches.",
    ),
];

/// The role a form begins with: who comes into a team works with it. A viewer is a choice.
const FIRST_ROLE: usize = 1;

fn button(id: &'static str, label: &'static str) -> Button {
    overlay::button(id, label)
}

// ------------------------------------------------------------------------------------------
// Rename
// ------------------------------------------------------------------------------------------

struct RenameForm {
    data: Entity<TeamData>,
    workspace: String,
    /// The repository that gets the name; none: the workspace itself does.
    repo: Option<String>,
    name: Entity<InputState>,
    sent: bool,
    refusal: Option<SharedString>,
    dialog: Option<DialogId>,
}

/// Opens the form that gives a workspace another name.
pub fn open_rename(data: &Entity<TeamData>, workspace: &str, window: &mut Window, cx: &mut App) {
    let Some(named) = data.read(cx).row(workspace).map(|row| row.name.clone()) else {
        return;
    };
    rename(data, workspace, None, "Rename workspace".into(), named, window, cx);
}

/// Opens the form that gives a repository of a workspace another name.
pub fn open_rename_repo(data: &Entity<TeamData>, workspace: &str, repo: &str, window: &mut Window, cx: &mut App) {
    let held = data.read(cx).workspace(workspace);
    let Some(named) = held.and_then(|held| held.repo(repo)).map(|repo| repo.name.clone()) else {
        return;
    };
    let title = format!("Rename {named}");
    rename(data, workspace, Some(repo.to_string()), title.into(), named, window, cx);
}

fn rename(
    data: &Entity<TeamData>,
    workspace: &str,
    repo: Option<String>,
    title: SharedString,
    named: String,
    window: &mut Window,
    cx: &mut App,
) {
    let (data, workspace) = (data.clone(), workspace.to_string());
    let form = cx.new(|cx| {
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("The name your teammates see")
                .default_value(named)
        });
        cx.observe(&name, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(
            &name,
            window,
            |this: &mut RenameForm, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.save(window, cx);
                }
            },
        )
        .detach();
        RenameForm {
            data,
            workspace,
            repo,
            name,
            sent: false,
            refusal: None,
            dialog: None,
        }
    });
    let dialog = overlay::open(title, Width::Form, &form, window, cx);
    form.update(cx, |form, cx| {
        form.dialog = Some(dialog);
        form.name.update(cx, |input, cx| input.focus(window, cx));
    });
}

impl RenameForm {
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        if self.sent || name.is_empty() {
            return;
        }
        (self.sent, self.refusal) = (true, None);
        cx.notify();
        let state = self.data.read(cx).app_state().clone();
        let (data, id, repo) = (self.data.clone(), self.workspace.clone(), self.repo.clone());
        let task = state.read(cx).call(cx, move |client| match repo {
            Some(repo) => calls::rename_repo(client, &id, &repo, &name),
            None => calls::rename(client, &id, &name),
        });
        cx.spawn_in(window, async move |this, cx| {
            let answer = task.await.map_err(|error| error.to_string());
            let refused = answer.as_ref().err().cloned();
            data.update(cx, |data, cx| match answer {
                Ok(workspace) => data.took_workspace(workspace, cx),
                Err(_) => data.refresh(cx),
            });
            let shown = this.update_in(cx, |this, window, cx| {
                match refused.clone() {
                    None => {
                        if let Some(dialog) = this.dialog {
                            window.close_dialog_by_id(dialog, cx);
                        }
                    }
                    Some(why) => {
                        let why = plain_refusal(&why, &[("name", "The name")]);
                        (this.sent, this.refusal) = (false, Some(why.into()));
                    }
                }
                cx.notify();
                window.has_active_dialog(cx)
            });
            if let (Some(why), Err(_) | Ok(false)) = (refused, shown) {
                state.update(cx, |s, cx| s.say(why, Tone::Bad, cx));
            }
        })
        .detach();
    }
}

impl Render for RenameForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let empty = self.name.read(cx).value().trim().is_empty();
        let body = v_flex()
            .gap(theme::MD)
            .child(field("Name", Input::new(&self.name), self.refusal.clone(), &p))
            .child(quiet(RENAME_NOTE, &p));
        let foot = overlay::foot()
            .child(overlay::cancel("team-rename-cancel", self.sent).on_click(|_, window, cx| window.close_dialog(cx)))
            .child(
                button("team-rename-save", "Save")
                    .primary()
                    .loading(self.sent)
                    .disabled(empty || self.sent)
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            );
        overlay::inside(body, foot, window)
    }
}

// ------------------------------------------------------------------------------------------
// Admit
// ------------------------------------------------------------------------------------------

struct AdmitForm {
    data: Entity<TeamData>,
    join: String,
    /// The request as it was when the dialog opened: it stays readable when it is gone.
    request: Option<JoinRequest>,
    /// Which of [`ROLES`] is chosen.
    role: usize,
    /// What is on its way: admit (`true`) or refuse.
    sent: Option<bool>,
    refusal: Option<SharedString>,
    dialog: Option<DialogId>,
}

/// Opens the dialog that lets somebody in, or not.
pub fn open_admit(data: &Entity<TeamData>, join: &str, window: &mut Window, cx: &mut App) {
    let request = find_request(data, join, cx);
    let title = match request.as_ref().map(|r| r.workspace_name.trim()) {
        Some(name) if !name.is_empty() => format!("Admit to {name}"),
        _ => "Admit".to_string(),
    };
    let (data, join) = (data.clone(), join.to_string());
    let form = cx.new(|cx| {
        cx.observe(&data, |_, _, cx| cx.notify()).detach();
        AdmitForm {
            data,
            join,
            request,
            role: FIRST_ROLE,
            sent: None,
            refusal: None,
            dialog: None,
        }
    });
    let dialog = overlay::open(title, Width::Form, &form, window, cx);
    form.update(cx, |form, _| form.dialog = Some(dialog));
}

fn find_request(data: &Entity<TeamData>, join: &str, cx: &App) -> Option<JoinRequest> {
    let link = data.read(cx).link.clone()?;
    link.joins.iter().find(|request| request.id == join).cloned()
}

impl AdmitForm {
    fn answer(&mut self, admit: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.sent.is_some() {
            return;
        }
        (self.sent, self.refusal) = (Some(admit), None);
        cx.notify();
        let state = self.data.read(cx).app_state().clone();
        let (data, join, role) = (self.data.clone(), self.join.clone(), ROLES[self.role.min(1)].0);
        let task = state.read(cx).call(cx, move |client| match admit {
            true => calls::admit(client, &join, role),
            false => calls::refuse(client, &join),
        });
        cx.spawn_in(window, async move |this, cx| {
            let refused = task.await.err().map(|error| error.to_string());
            data.update(cx, |data, cx| data.refresh(cx));
            let shown = this.update_in(cx, |this, window, cx| {
                match refused.clone() {
                    None => {
                        if let Some(dialog) = this.dialog {
                            window.close_dialog_by_id(dialog, cx);
                        }
                    }
                    Some(why) => {
                        let why = plain_refusal(&why, &[("role", "The role"), ("admit", "The answer")]);
                        (this.sent, this.refusal) = (None, Some(why.into()));
                    }
                }
                cx.notify();
                window.has_active_dialog(cx)
            });
            if let (Some(why), Err(_) | Ok(false)) = (refused, shown) {
                state.update(cx, |s, cx| s.say(why, Tone::Bad, cx));
            }
        })
        .detach();
    }

    fn roles(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let rows = ROLES.map(|(_, name, text)| (name, SharedString::from(text)));
        one_of("team-admit-role", &rows, Some(self.role), self.sent.is_some(), p)
            .on_click(cx.listener(|this, at: &usize, _, cx| {
                this.role = (*at).min(ROLES.len() - 1);
                cx.notify();
            }))
            .into_any_element()
    }
}

impl Render for AdmitForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let waits = find_request(&self.data, &self.join, cx).is_some();
        let Some(request) = self.request.clone().filter(|_| waits || self.sent.is_some()) else {
            // Answered from somewhere else, or the invite ended.
            let body = quiet("This request is gone: it was answered, or its invite ended.", &p);
            let foot = overlay::foot()
                .child(button("team-admit-close", "Close").on_click(|_, window, cx| window.close_dialog(cx)));
            return overlay::inside(body, foot, window);
        };
        let busy = self.sent.is_some();
        let name = match request.name.trim() {
            "" => "Someone".to_string(),
            name => name.to_string(),
        };
        let who = h_flex()
            .w_full()
            .min_w_0()
            .gap(theme::SM)
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(theme::BODY)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.ink)
                    .child(name),
            )
            .child(
                div()
                    .flex_none()
                    .text_size(theme::CAPTION)
                    .text_color(p.dim)
                    .font_features(theme::tabular())
                    .child(request.address.clone()),
            );
        let body = v_flex()
            .gap(theme::MD)
            .child(who)
            .child(
                v_flex()
                    .w_full()
                    .gap(theme::XS)
                    .child(label("Fingerprint", &p))
                    .child(fingerprint_box(&request.fingerprint, &p, cx)),
            )
            .child(plain(ADMIT_NOTE, &p))
            .child(
                v_flex()
                    .w_full()
                    .gap(theme::XS)
                    .child(label("Role", &p))
                    .child(self.roles(&p, cx))
                    .children(self.refusal.clone().map(|why| refused(why, &p))),
            );
        let foot = overlay::foot()
            .child(
                button("team-admit-refuse", "Refuse")
                    .loading(self.sent == Some(false))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.answer(false, window, cx))),
            )
            .child(overlay::gap())
            .child(overlay::cancel("team-admit-cancel", busy).on_click(|_, window, cx| window.close_dialog(cx)))
            .child(
                button("team-admit-ok", "Admit")
                    .primary()
                    .loading(self.sent == Some(true))
                    .disabled(busy)
                    .on_click(cx.listener(|this, _, window, cx| this.answer(true, window, cx))),
            );
        overlay::inside(body, foot, window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_is_let_in_as_more_than_a_participant_and_that_is_the_first_choice() {
        assert_eq!(ROLES[0].0, team::VIEWER);
        assert_eq!(ROLES[FIRST_ROLE].0, team::PARTICIPANT);
        assert!(ROLES.iter().all(|(role, ..)| *role != team::ADMIN));
    }
}
