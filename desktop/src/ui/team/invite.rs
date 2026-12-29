//! The invite of a workspace: the link and the code the admin passes on.
//!
//! ```text
//!  Invite to cart-demo
//!  Link   ╭ argus-team:O5PWGYLSOQ5GGYLSOQ…                    [Copy] ╮
//!  Code   K7M 2QX                                             [Copy]
//!  Send the link and the code in two different ways.
//!  It works once and ends at 11:02.
//!  Close invite                                                 Done
//! ```
//!
//! The link and the code come back from `POST …/invite` alone and live in this dialog only: they
//! are in no other state of the app, in no preference and in no log line, and they are gone
//! when the dialog closes. An invite that is open already cannot be shown again; the dialog
//! says so and offers a new one, which ends the one before.

use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, FontWeight, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, Task, Window, div,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::dialog::DialogId;
use gpui_component::skeleton::Skeleton;
use gpui_component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};

use super::calls;
use super::data::TeamData;
use super::dialogs::{label, mono_box, plain, quiet, refused};
use crate::api::team::{Invite, unix_of};
use crate::theme::{self, Palette};
use crate::ui::overlay::{self, Width};
use crate::ui::widgets::{Tone, local_time, unix_now};

/// How the link and the code should travel.
pub const TWO_WAYS: &str = "Send the link and the code in two different ways.";
/// Why.
pub const TWO_WAYS_WHY: &str = "For example the link in a chat and the code by voice. Whoever has both can ask to \
                                join, and you still admit them yourself.";
/// What is said of an invite that was opened before this dialog.
pub const STANDING: &str = "Its link and its code were shown once, and Argus does not keep them. A new invite ends \
                            this one.";

/// A code in two halves, as it is read out: `K7M 2QX`.
pub fn spoken(code: &str) -> String {
    let letters: Vec<char> = code.chars().filter(|c| !c.is_whitespace()).collect();
    let half = letters.len().div_ceil(2);
    let (first, second) = letters.split_at(half.min(letters.len()));
    match second.is_empty() {
        true => first.iter().collect(),
        false => format!(
            "{} {}",
            first.iter().collect::<String>(),
            second.iter().collect::<String>()
        ),
    }
}

/// How many characters of a link stand in one line of its box. A link is one long word: it is
/// cut into lines of the same length, so that no line ends where a hyphen happens to be.
const LINK_LINE: usize = 52;

/// A link as the dialog shows it: every character, in lines of [`LINK_LINE`].
pub fn link_lines(link: &str) -> Vec<String> {
    let letters: Vec<char> = link.trim().chars().collect();
    letters.chunks(LINK_LINE).map(|line| line.iter().collect()).collect()
}

/// The hour and the minute of a moment on this computer's clock: `11:02`.
fn clock(at: i64) -> Option<String> {
    let time = local_time(at as f64)?;
    Some(format!("{:02}:{:02}", time.hour, time.minute))
}

/// When an invite ends, in a sentence; `None` when it has ended. `at`: the time on the clock.
pub fn ends_words(expires: Option<i64>, now: i64, at: Option<String>) -> Option<String> {
    match (expires, at) {
        (Some(expires), _) if expires <= now => None,
        (Some(_), Some(at)) => Some(format!("It works once and ends at {at}.")),
        _ => Some("It works once and ends after 10 minutes.".into()),
    }
}

/// What the dialog shows.
enum Shown {
    /// The invite is asked for.
    Loading,
    /// The link and the code. They are nowhere else.
    Open(Invite),
    /// An invite was open before the dialog: when it ends.
    Standing(String),
    /// The invite could not be made.
    Failed(SharedString),
}

/// What was copied a moment ago.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Copied {
    Link,
    Code,
}

struct InviteView {
    data: Entity<TeamData>,
    workspace: String,
    shown: Shown,
    /// The invite is being closed.
    closing: bool,
    copied: Option<Copied>,
    /// Takes "Copied" back, and draws anew when the invite ends.
    _copied: Option<Task<()>>,
    _ends: Option<Task<()>>,
    dialog: Option<DialogId>,
}

/// Opens the invite of a workspace. A workspace without an open invite gets one at once.
pub fn open(data: &Entity<TeamData>, workspace: &str, window: &mut Window, cx: &mut App) {
    let held = data.read(cx).workspace.clone().filter(|w| w.id == workspace);
    let title = match held.as_ref().map(|w| w.name.trim()) {
        Some(name) if !name.is_empty() => format!("Invite to {name}"),
        _ => "Invite".to_string(),
    };
    let standing = held
        .as_ref()
        .and_then(|w| w.invite.as_ref())
        .filter(|invite| invite.open && unix_of(&invite.expires_at).is_none_or(|ends| ends > unix_now()))
        .map(|invite| invite.expires_at.clone());
    let (data, workspace) = (data.clone(), workspace.to_string());
    let view = cx.new(|cx| {
        let mut view = InviteView {
            data,
            workspace,
            shown: Shown::Loading,
            closing: false,
            copied: None,
            _copied: None,
            _ends: None,
            dialog: None,
        };
        match standing {
            Some(ends) => view.shown = Shown::Standing(ends),
            None => view.make(cx),
        }
        view
    });
    let dialog = overlay::open(title, Width::Form, &view, window, cx);
    view.update(cx, |view, _| view.dialog = Some(dialog));
}

impl InviteView {
    /// Asks the engine for an invite: the one answer that has the link and the code.
    fn make(&mut self, cx: &mut Context<Self>) {
        self.shown = Shown::Loading;
        cx.notify();
        let state = self.data.read(cx).app_state().clone();
        let (data, id) = (self.data.clone(), self.workspace.clone());
        let task = state.read(cx).call(cx, move |client| calls::invite(client, &id));
        cx.spawn(async move |this, cx| {
            let answer = task.await;
            data.update(cx, |data, cx| data.refresh(cx));
            this.update(cx, |this, cx| {
                match answer {
                    Ok(invite) => {
                        // Draw again at the moment it ends.
                        let left = unix_of(&invite.expires_at).map(|ends| (ends - unix_now()).max(0) as u64);
                        this._ends = left.map(|left| {
                            cx.spawn(async move |this, cx| {
                                cx.background_executor().timer(Duration::from_secs(left + 1)).await;
                                this.update(cx, |_, cx| cx.notify()).ok();
                            })
                        });
                        this.shown = Shown::Open(invite);
                    }
                    Err(error) => this.shown = Shown::Failed(error.to_string().replace('`', "").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Ends the invite at the engine and closes the dialog.
    fn close_invite(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.closing {
            return;
        }
        self.closing = true;
        cx.notify();
        let state = self.data.read(cx).app_state().clone();
        let (data, id) = (self.data.clone(), self.workspace.clone());
        let task = state.read(cx).call(cx, move |client| calls::close_invite(client, &id));
        cx.spawn_in(window, async move |this, cx| {
            let failed = task.await.err().map(|error| error.to_string());
            data.update(cx, |data, cx| data.refresh(cx));
            let (text, tone) = match &failed {
                None => ("The invite is closed.".to_string(), Tone::Ok),
                Some(why) => (why.clone(), Tone::Bad),
            };
            state.update(cx, |state, cx| state.say(text, tone, cx));
            this.update_in(cx, |this, window, cx| {
                this.closing = false;
                if let (None, Some(dialog)) = (&failed, this.dialog) {
                    window.close_dialog_by_id(dialog, cx);
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn copy(&mut self, what: Copied, cx: &mut Context<Self>) {
        let Shown::Open(invite) = &self.shown else { return };
        let text = match what {
            Copied::Link => invite.link.clone(),
            Copied::Code => invite.code.clone(),
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.copied = Some(what);
        self._copied = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            this.update(cx, |this, cx| {
                this.copied = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn copy_button(&self, what: Copied, cx: &mut Context<Self>) -> AnyElement {
        let (id, label) = match (what, self.copied == Some(what)) {
            (Copied::Link, false) => ("team-invite-copy-link", "Copy"),
            (Copied::Link, true) => ("team-invite-copy-link", "Copied"),
            (Copied::Code, false) => ("team-invite-copy-code", "Copy"),
            (Copied::Code, true) => ("team-invite-copy-code", "Copied"),
        };
        Button::new(id)
            .label(label)
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .on_click(cx.listener(move |this, _, _, cx| this.copy(what, cx)))
            .into_any_element()
    }

    fn open_body(&self, invite: &Invite, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let expires = unix_of(&invite.expires_at);
        let ends = ends_words(expires, unix_now(), expires.and_then(clock));
        let link = link_lines(&invite.link);
        let code = h_flex()
            .w_full()
            .gap(theme::MD)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_family(theme::mono(cx))
                    .text_size(theme::TITLE)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(p.ink)
                    .child(spoken(&invite.code)),
            )
            .child(div().flex_none().child(self.copy_button(Copied::Code, cx)));
        v_flex()
            .gap(theme::MD)
            .child(
                v_flex()
                    .w_full()
                    .gap(theme::XS)
                    .child(
                        h_flex()
                            .w_full()
                            .child(div().flex_1().child(label("Link", p)))
                            .child(div().flex_none().child(self.copy_button(Copied::Link, cx))),
                    )
                    .child(mono_box(
                        v_flex().children(link.into_iter().map(|line| div().whitespace_nowrap().child(line))),
                        None,
                        p,
                        cx,
                    )),
            )
            .child(v_flex().w_full().gap(theme::XS).child(label("Code", p)).child(code))
            .child(
                v_flex()
                    .w_full()
                    .gap(theme::XS)
                    .child(
                        div()
                            .w_full()
                            .text_size(theme::MESSAGE)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.ink)
                            .child(TWO_WAYS),
                    )
                    .child(quiet(TWO_WAYS_WHY, p)),
            )
            .child(match ends {
                Some(ends) => plain(ends, p),
                None => refused(
                    "This invite has ended. Close it, and open a new one when you need it.",
                    p,
                ),
            })
            .into_any_element()
    }
}

/// The dialog while the invite is asked for: its parts as grey shapes.
fn loading(p: &Palette) -> AnyElement {
    v_flex()
        .gap(theme::MD)
        .child(label("Link", p))
        .child(Skeleton::new().w_full().h(gpui::px(36.)))
        .child(label("Code", p))
        .child(Skeleton::new().w(gpui::px(120.)).h(gpui::px(28.)))
        .into_any_element()
}

impl Render for InviteView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let close = |label: &'static str| {
            overlay::button("team-invite-done", label).on_click(|_, window, cx| window.close_dialog(cx))
        };
        let close_invite = |this: &Self, cx: &mut Context<Self>| {
            overlay::button("team-invite-close", "Close invite")
                .loading(this.closing)
                .disabled(this.closing)
                .on_click(cx.listener(|this, _, window, cx| this.close_invite(window, cx)))
        };
        let (body, foot) = match &self.shown {
            Shown::Loading => (loading(&p), overlay::foot().child(close("Cancel"))),
            Shown::Failed(why) => {
                let body = v_flex()
                    .gap(theme::SM)
                    .child(plain("The invite could not be made.", &p))
                    .child(refused(why.clone(), &p))
                    .into_any_element();
                let again = overlay::button("team-invite-again", "Try again")
                    .primary()
                    .on_click(cx.listener(|this, _, _, cx| this.make(cx)));
                (body, overlay::foot().child(close("Cancel")).child(again))
            }
            Shown::Standing(ends) => {
                let at = unix_of(ends).and_then(clock);
                let open = match at {
                    Some(at) => format!("An invite is open until {at}."),
                    None => "An invite is open.".to_string(),
                };
                let body = v_flex()
                    .gap(theme::SM)
                    .child(plain(open, &p))
                    .child(quiet(STANDING, &p))
                    .into_any_element();
                let new = overlay::button("team-invite-new", "New invite")
                    .primary()
                    .disabled(self.closing)
                    .on_click(cx.listener(|this, _, _, cx| this.make(cx)));
                let foot = overlay::foot()
                    .child(close_invite(self, cx))
                    .child(overlay::gap())
                    .child(close("Cancel"))
                    .child(new);
                (body, foot)
            }
            Shown::Open(invite) => {
                let invite = invite.clone();
                let body = self.open_body(&invite, &p, cx);
                let foot = overlay::foot()
                    .child(close_invite(self, cx))
                    .child(overlay::gap())
                    .child(close("Done").primary());
                (body, foot)
            }
        };
        overlay::inside(body, foot, window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_shown_in_two_halves() {
        assert_eq!(spoken("K7M2QX"), "K7M 2QX");
        assert_eq!(spoken(" K7M2QX "), "K7M 2QX");
        assert_eq!(spoken("ABCDE"), "ABC DE");
        assert_eq!(spoken("A"), "A");
        assert_eq!(spoken(""), "");
    }

    #[test]
    fn a_link_is_shown_whole_in_lines_of_one_length() {
        let link = format!("argus-team:{}", "O5PWGYLSOQ".repeat(12));
        let lines = link_lines(&link);
        assert_eq!(lines.len(), 3);
        assert!(lines[..2].iter().all(|line| line.chars().count() == LINK_LINE));
        assert_eq!(lines.concat(), link);
        assert_eq!(link_lines(" argus-team:O5PW "), ["argus-team:O5PW"]);
        assert!(link_lines("").is_empty());
    }

    #[test]
    fn an_invite_says_when_it_ends_and_that_it_has() {
        assert_eq!(
            ends_words(Some(1_000), 400, Some("11:02".into())).as_deref(),
            Some("It works once and ends at 11:02.")
        );
        assert_eq!(ends_words(Some(1_000), 1_000, Some("11:02".into())), None);
        assert_eq!(ends_words(Some(1_000), 2_000, None), None);
        // A time this version cannot read: the rule of every invite.
        assert_eq!(
            ends_words(None, 400, None).as_deref(),
            Some("It works once and ends after 10 minutes.")
        );
    }

    #[test]
    fn the_dialog_says_how_the_link_and_the_code_travel() {
        assert_eq!(TWO_WAYS, "Send the link and the code in two different ways.");
        assert!(STANDING.contains("does not keep them"));
    }
}
