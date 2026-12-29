//! The members of a workspace, and what its admin does with them.
//!
//! ```text
//!  Members of cart-demo
//!  A viewer reads. A participant also posts, shares and fetches. Only you invite, …
//!  ● Bat (you)     3f2a 9c1d 5e7b 8042                                  Admin
//!  ● Saraa         81c4 e02b 97d3 5a6f             [Participant ▾]   [Remove]
//!  ○ Tomo          d09b 5f37 a2e8 4c16             [Viewer ▾]        [Remove]
//!                                                                       Done
//! ```
//!
//! The list is the one of the page (`TeamData`), so a member who comes or goes shows here too.
//! A role is changed by its select at once. "Remove" only opens the question; the member is cut
//! off after "Remove member". Somebody who is not the admin sees the same list without the
//! selects and without "Remove".

use std::collections::BTreeSet;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::DropdownMenu as _;
use gpui_component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};

use super::calls;
use super::data::TeamData;
use super::dialogs::{quiet, refused};
use super::forms::ROLES;
use super::panel::{dot_of, presence_words};
use super::words;
use crate::api::team::{self, Member, Workspace};
use crate::theme::{self, Palette};
use crate::ui::overlay::{self, Question, Width};
use crate::ui::parts;
use crate::ui::widgets::{self, unix_now, wide_tip};

/// What the roles are, for the admin and for everybody else.
pub const FOR_ADMIN: &str = "A viewer reads. A participant also posts, shares and fetches branches. Only you invite, \
                             admit and remove.";
pub const FOR_OTHERS: &str = "A viewer reads. A participant also posts, shares and fetches branches. Only the admin \
                              changes a role or removes a member.";
/// What removing a member means. Only this computer, the admin's, cuts the member off at once:
/// every other member's computer learns of it from this one, the next time the two are
/// connected.
pub const REMOVE_TEXT: &str = "This computer cuts them off at once. Each other member's computer does so when it next \
                               hears from this computer: keep the team link on here until every member was online once. \
                               What they fetched before stays with them.";

/// Whether the admin can change this member: everybody but the admin's own computer.
pub fn can_change(workspace: &Workspace, member: &Member) -> bool {
    workspace.is_admin() && !member.me && member.role != team::ADMIN && member.id != workspace.admin
}

/// The question before a member is removed.
pub fn remove_title(member: &str, workspace: &str) -> String {
    let member = match member.trim() {
        "" => "this member",
        name => name,
    };
    match workspace.trim() {
        "" => format!("Remove {member}?"),
        workspace => format!("Remove {member} from {workspace}?"),
    }
}

struct MembersView {
    data: Entity<TeamData>,
    workspace: String,
    /// The members whose change is on its way.
    busy: BTreeSet<String>,
    refusal: Option<SharedString>,
}

/// Opens the list of the members of a workspace.
pub fn open(data: &Entity<TeamData>, workspace: &str, window: &mut Window, cx: &mut App) {
    let held = data.read(cx).workspace.clone().filter(|w| w.id == workspace);
    let title = match held.as_ref().map(|w| w.name.trim()) {
        Some(name) if !name.is_empty() => format!("Members of {name}"),
        _ => "Members".to_string(),
    };
    let (data, workspace) = (data.clone(), workspace.to_string());
    let view = cx.new(|cx| {
        cx.observe(&data, |_, _, cx| cx.notify()).detach();
        MembersView {
            data,
            workspace,
            busy: BTreeSet::new(),
            refusal: None,
        }
    });
    overlay::open(title, Width::Large, &view, window, cx);
}

impl MembersView {
    /// Gives a member another role (`Some`), or removes the member.
    fn change(&mut self, member: String, role: Option<&'static str>, cx: &mut Context<Self>) {
        if !self.busy.insert(member.clone()) {
            return;
        }
        self.refusal = None;
        cx.notify();
        let state = self.data.read(cx).app_state().clone();
        let (data, id, asked) = (self.data.clone(), self.workspace.clone(), member.clone());
        let task = state.read(cx).call(cx, move |client| match role {
            Some(role) => calls::set_role(client, &id, &asked, role),
            None => calls::remove_member(client, &id, &asked),
        });
        cx.spawn(async move |this, cx| {
            let answer = task.await;
            let refused = answer.as_ref().err().map(|error| error.to_string().replace('`', ""));
            match answer {
                Ok(workspace) => data.update(cx, |data, cx| data.took_workspace(workspace, cx)),
                Err(_) => data.update(cx, |data, cx| data.refresh(cx)),
            }
            let shown = this.update(cx, |this, cx| {
                this.busy.remove(&member);
                this.refusal = refused.clone().map(Into::into);
                cx.notify();
            });
            // The dialog was closed meanwhile: the refusal is said under the page.
            if let (Some(why), Err(_)) = (refused, shown) {
                state.update(cx, |s, cx| s.say(why, widgets::Tone::Bad, cx));
            }
        })
        .detach();
    }

    fn row(
        &self,
        workspace: &Workspace,
        member: &Member,
        listening: bool,
        p: &Palette,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let state = workspace.presence_of(member, listening);
        let name: SharedString = match member.me {
            true => format!("{} (you)", member.name).into(),
            false => member.name.clone().into(),
        };
        let busy = self.busy.contains(&member.id);
        let view = cx.entity().downgrade();
        let right: AnyElement = if can_change(workspace, member) {
            let current = member.role.clone();
            let select = Button::new(SharedString::from(format!("team-member-role-{}", member.id)))
                .label(words::role(&member.role).to_string())
                .dropdown_caret(true)
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .loading(busy)
                .disabled(busy)
                .dropdown_menu({
                    let (view, id, p) = (view.clone(), member.id.clone(), *p);
                    move |menu, _, _| {
                        ROLES.iter().fold(menu, |menu, (role, name, text)| {
                            let (view, id, role) = (view.clone(), id.clone(), *role);
                            let on = current == role;
                            let item = parts::menu_item(*name, &[(*text).into()], &p);
                            menu.item(item.checked(on).on_click(move |_, _, cx| {
                                if !on {
                                    let id = id.clone();
                                    view.update(cx, |this, cx| this.change(id, Some(role), cx)).ok();
                                }
                            }))
                        })
                    }
                });
            let (id, who, place) = (member.id.clone(), member.name.clone(), workspace.name.clone());
            let remove = Button::new(SharedString::from(format!("team-member-remove-{}", member.id)))
                .label("Remove")
                .ghost()
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .disabled(busy)
                .on_click(move |_, window, cx| {
                    let (view, id) = (view.clone(), id.clone());
                    Question::new(remove_title(&who, &place))
                        .text(REMOVE_TEXT)
                        .deletes("Remove member")
                        .ask(window, cx, move |_, cx| {
                            let id = id.clone();
                            view.update(cx, |this, cx| this.change(id, None, cx)).ok();
                        });
                });
            // A member who left has no role to change: the word, and the way off the list.
            let left = member.left.then(|| {
                div()
                    .flex_none()
                    .text_size(theme::CAPTION)
                    .text_color(p.dim)
                    .child(words::role_of(member).to_string())
            });
            h_flex()
                .flex_none()
                .gap(theme::SM)
                .children((!member.left).then_some(select))
                .children(left)
                .child(remove)
                .into_any_element()
        } else {
            div()
                .flex_none()
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child(words::role_of(member).to_string())
                .into_any_element()
        };
        h_flex()
            .id(SharedString::from(format!("team-members-row-{}", member.id)))
            .w_full()
            .min_w_0()
            .min_h(px(44.))
            .px(theme::MD)
            .py(theme::SM)
            .gap(theme::MD)
            .child(widgets::state_dot(
                SharedString::from(format!("team-members-dot-{}", member.id)),
                dot_of(member, state),
                p,
            ))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        div()
                            .truncate()
                            .text_size(theme::MESSAGE)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.ink)
                            .child(name),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_family(theme::mono(cx))
                            .text_size(theme::LABEL)
                            .text_color(p.dim)
                            .child(words::fingerprint(&member.id, true)),
                    ),
            )
            .child(right)
            .tooltip(wide_tip(format!(
                "{}\n{}",
                presence_words(member, state, unix_now()),
                words::fingerprint(&member.id, false)
            )))
            .into_any_element()
    }
}

impl Render for MembersView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let held = self.data.read(cx).workspace.clone().filter(|w| w.id == self.workspace);
        let done = overlay::button("team-members-done", "Done")
            .primary()
            .on_click(|_, window, cx| window.close_dialog(cx));
        let Some(workspace) = held else {
            // Left, or removed by the admin, while the dialog was open.
            let body = quiet("This workspace is not here any more.", &p);
            return overlay::inside(body, overlay::foot().child(done), window);
        };
        let listening = self.data.read(cx).link.as_ref().is_some_and(|link| link.listening);
        let rows: Vec<AnyElement> = workspace
            .members
            .iter()
            .map(|member| self.row(&workspace, member, listening, &p, cx))
            .collect();
        let note = match workspace.is_admin() {
            true => FOR_ADMIN,
            false => FOR_OTHERS,
        };
        let body = v_flex()
            .gap(theme::MD)
            .child(quiet(note, &p))
            .child(
                div()
                    .id("team-members-rows")
                    .w_full()
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .child(parts::card_rows(rows, &p)),
            )
            .when_some(self.refusal.clone(), |body, why| body.child(refused(why, &p)));
        overlay::inside(body, overlay::foot().child(done), window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn member(id: &str, role: &str, me: bool) -> Member {
        Member {
            id: id.into(),
            role: role.into(),
            me,
            ..Default::default()
        }
    }

    #[test]
    fn only_the_admin_changes_a_member_and_never_the_admin() {
        let admin = Workspace {
            role: team::ADMIN.into(),
            admin: "a".into(),
            me: "a".into(),
            ..Default::default()
        };
        assert!(can_change(&admin, &member("b", team::PARTICIPANT, false)));
        assert!(can_change(&admin, &member("c", team::VIEWER, false)));
        assert!(!can_change(&admin, &member("a", team::ADMIN, true)));
        // Whatever the answer says of the role: the admin's computer is never changed.
        assert!(!can_change(&admin, &member("a", team::VIEWER, false)));
        assert!(!can_change(&admin, &member("d", team::ADMIN, false)));
        let participant = Workspace {
            role: team::PARTICIPANT.into(),
            admin: "a".into(),
            me: "b".into(),
            ..Default::default()
        };
        assert!(!can_change(&participant, &member("c", team::VIEWER, false)));
    }

    #[test]
    fn the_question_names_who_goes_and_from_where() {
        assert_eq!(remove_title("Tomo", "cart-demo"), "Remove Tomo from cart-demo?");
        assert_eq!(remove_title("Tomo", " "), "Remove Tomo?");
        assert_eq!(remove_title(" ", "cart-demo"), "Remove this member from cart-demo?");
        // Only the admin's computer cuts off at once: the others when they hear from it.
        assert!(REMOVE_TEXT.starts_with("This computer cuts them off at once."));
        assert!(REMOVE_TEXT.contains(
            "Each other member's computer does so when it next hears from this computer: keep the team link on"
        ));
        assert!(REMOVE_TEXT.ends_with("What they fetched before stays with them."));
        assert!(FOR_ADMIN.contains("Only you") && FOR_OTHERS.contains("Only the admin"));
    }
}
