//! The invite of a workspace: for whom it is, then the link and the code the admin passes on.
//!
//! ```text
//!  Invite to shop                          then:
//!  (x) The whole team                      Link   ╭ argus-team:O5PWGYLSOQ…        [Copy] ╮
//!      For 11 people until tomorrow …      Code   K7M 2QX                         [Copy]
//!  ( ) One person                          Send the link and the code in two different ways.
//!      Once, for 10 minutes …              3 joined so far. It ends tomorrow, 14:02.
//!               Cancel  Make invite        192.168.1.20 reached this computer at 17:26.
//!                                          End this invite                          Done
//! ```
//!
//! What keeps the others from reaching this computer (its firewall) stands first in both. While
//! members' agents may work on this computer, both say so: whoever comes in can send one.
//!
//! While an invite is open the dialog begins at the second half: the engine gives the open one
//! to its admin again. The link and the code live in this dialog only: they are in no other
//! state of the app, in no preference and in no log line, and they are gone when it closes.

use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, FontWeight, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, Task, Window, div,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::dialog::DialogId;
use gpui_component::skeleton::Skeleton;
use gpui_component::{Disableable as _, Sizable as _, WindowExt as _, h_flex, v_flex};

use super::data::TeamData;
use super::dialogs::{label, mono_box, notice, plain, quiet, refused};
use super::form_parts::one_of;
use super::{calls, core_words, link_words, words};
use crate::api::team::{self, Invite, InviteState, InviteTerms, Workspace, unix_of};
use crate::theme::{self, Palette};
use crate::ui::overlay::{self, Width};
use crate::ui::widgets::{self, Tone, local_time, unix_now};

/// How the link and the code should travel.
pub const TWO_WAYS: &str = "Send the link and the code in two different ways.";
/// Why.
pub const TWO_WAYS_WHY: &str = "For example the link in a chat and the code by voice.";
/// What an invite for the whole team opens, before it is made and while it is open.
pub const WHOLE_TEAM: &str = "Anybody on your network with this link and code can join and see the code.";
/// Why nobody can be invited.
pub const FULL: &str = "A workspace has at most 12 members.";
/// The most members a workspace has.
pub const MOST_MEMBERS: i64 = 12;
/// How long an invite for the whole team stays open, in minutes.
pub const A_DAY: i64 = 24 * 60;

/// How many more can be let in: as the engine counts them, else from the members that are there.
pub fn free_places(free: Option<i64>, workspace: Option<&Workspace>) -> i64 {
    let here = || {
        workspace.map_or(1, |workspace| {
            workspace.members.iter().filter(|m| !m.left).count() as i64
        })
    };
    free.unwrap_or_else(|| MOST_MEMBERS - here()).clamp(0, MOST_MEMBERS)
}

/// The two choices: for the whole team, or for one person whom the admin lets in.
pub fn choices(free: i64, ends: &str) -> [(&'static str, SharedString); 2] {
    let people = match free {
        1 => "1 more person".to_string(),
        n => format!("{n} people"),
    };
    [
        (
            "The whole team",
            format!("For {people} until {ends}. Who has the link and the code comes in as a participant.").into(),
        ),
        ("One person", "Once, for 10 minutes. You let the person in.".into()),
    ]
}

/// What the choice `at` asks of the engine.
pub fn terms(at: usize, free: i64) -> InviteTerms {
    match at {
        0 => InviteTerms {
            uses: Some(free),
            minutes: Some(A_DAY),
            admit: Some(team::PARTICIPANT),
        },
        _ => InviteTerms::default(),
    }
}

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

/// How an open invite stands: who came with it, and when it ends. `None`: it has ended.
pub fn standing(invite: &Invite, now: i64, local: words::Local) -> Option<String> {
    let ends = unix_of(&invite.expires_at);
    if ends.is_some_and(|ends| ends <= now) || (invite.uses > 0 && invite.uses_left == 0 && invite.used > 0) {
        return None;
    }
    let ends = ends.and_then(|ends| words::moment(ends, now, local));
    let ends = ends.map_or_else(|| "It ends by itself.".to_string(), |at| format!("It ends {at}."));
    Some(match (invite.admit.is_some(), invite.used) {
        (true, 0) => format!("Nobody joined yet. {ends}"),
        (true, used) => format!("{used} joined so far. {ends}"),
        (false, _) => format!("It works once, and you let the person in. {ends}"),
    })
}

/// The invite the dialog shows, and how it stands by the answers of the workspace.
#[derive(Default)]
struct Held {
    invite: Invite,
    /// The workspace named it once. An answer from before it was made does not.
    listed: bool,
    /// The workspace has none any more, or another one: it was used up or ended, and its link and
    /// code open nothing.
    over: bool,
}

impl Held {
    /// Takes over how many joined with it, and whether it is still open.
    fn follow(&mut self, now: Option<&InviteState>) {
        let this = now.filter(|now| now.open && now.expires_at == self.invite.expires_at);
        if let Some(now) = this {
            (self.invite.used, self.invite.uses_left) = (now.used, now.uses_left);
        }
        self.listed |= this.is_some();
        self.over = self.listed && this.is_none();
    }

    /// [`standing`]; `None`: it has ended.
    fn standing(&self, now: i64, local: words::Local) -> Option<String> {
        standing(&self.invite, now, local).filter(|_| !self.over)
    }
}

/// What the dialog shows.
enum Shown {
    /// For whom an invite is made.
    Choose,
    /// The open invite is asked for, or a new one.
    Loading,
    /// The link and the code. They are nowhere else.
    Open(Held),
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
    /// Which of [`choices`] is chosen.
    whom: usize,
    /// Why the invite could not be made or shown.
    refusal: Option<SharedString>,
    /// The invite is being closed.
    closing: bool,
    copied: Option<Copied>,
    /// Takes "Copied" back, and draws anew when the invite ends.
    _copied: Option<Task<()>>,
    _ends: Option<Task<()>>,
    dialog: Option<DialogId>,
}

/// Opens the invite of a workspace: the one that is open, or the choice of a new one.
pub fn open(data: &Entity<TeamData>, workspace: &str, window: &mut Window, cx: &mut App) {
    let row = data.read(cx).row(workspace).cloned();
    let held = data.read(cx).workspace(workspace).cloned();
    let title = match row.as_ref().map(|row| row.name.trim()) {
        Some(name) if !name.is_empty() => format!("Invite to {name}"),
        _ => "Invite".to_string(),
    };
    let is_open = held
        .as_ref()
        .and_then(|held| held.invite.as_ref())
        .is_some_and(|invite| invite.open && unix_of(&invite.expires_at).is_none_or(|ends| ends > unix_now()));
    let (data, workspace) = (data.clone(), workspace.to_string());
    let view = cx.new(|cx| {
        cx.observe(&data, |this: &mut InviteView, _, cx| this.follow(cx))
            .detach();
        let mut view = InviteView {
            data,
            workspace,
            shown: Shown::Choose,
            whom: 0,
            refusal: None,
            closing: false,
            copied: None,
            _copied: None,
            _ends: None,
            dialog: None,
        };
        if is_open {
            view.ask(None, cx);
        }
        view
    });
    let dialog = overlay::open(title, Width::Form, &view, window, cx);
    view.update(cx, |view, _| view.dialog = Some(dialog));
}

impl InviteView {
    fn free(&self, cx: &App) -> i64 {
        let data = self.data.read(cx);
        let free = data.row(&self.workspace).and_then(|row| row.free);
        free_places(free, data.workspace(&self.workspace).map(|held| &**held))
    }

    /// Asks the engine for an invite with these terms, or (`None`) for the one that is open.
    fn ask(&mut self, terms: Option<InviteTerms>, cx: &mut Context<Self>) {
        (self.shown, self.refusal) = (Shown::Loading, None);
        cx.notify();
        let state = self.data.read(cx).app_state().clone();
        let (data, id) = (self.data.clone(), self.workspace.clone());
        let task = state.read(cx).call(cx, move |client| match &terms {
            Some(terms) => calls::invite(client, &id, terms),
            None => calls::show_invite(client, &id),
        });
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
                        this.shown = Shown::Open(Held {
                            invite,
                            ..Default::default()
                        });
                        this.follow(cx);
                    }
                    Err(error) => {
                        this.shown = Shown::Choose;
                        this.refusal = Some(error.to_string().replace('`', "").into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Takes over how the open invite stands, as the workspace says it.
    fn follow(&mut self, cx: &mut Context<Self>) {
        let now = self.data.read(cx).workspace(&self.workspace).cloned();
        if let (Shown::Open(held), Some(now)) = (&mut self.shown, now) {
            held.follow(now.invite.as_ref());
            cx.notify();
        }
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
        let Shown::Open(Held { invite, .. }) = &self.shown else {
            return;
        };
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

    /// What keeps the others from reaching this computer.
    fn warnings(&self, p: &Palette, cx: &App) -> Vec<AnyElement> {
        let link = self.data.read(cx).link.as_deref();
        let warnings = link.map(link_words::warnings).unwrap_or_default();
        let warnings = warnings.into_iter();
        warnings.map(|why| widgets::text_banner(Tone::Warn, why, p)).collect()
    }

    /// Who comes in can let an agent work on this computer.
    fn comes_in(&self, p: &Palette, cx: &App) -> Option<AnyElement> {
        let workspace = self.data.read(cx).workspace(&self.workspace)?;
        let open = workspace.core.as_ref().and_then(|core| core.open) == Some(true);
        open.then(|| quiet(core_words::COMES_IN, p))
    }

    /// For whom the invite is, before it is made.
    fn choose_body(&self, free: i64, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        if free <= 0 {
            return plain(FULL, p);
        }
        let now = unix_now();
        let ends = words::moment(now + A_DAY * 60, now, &|at| local_time(at as f64));
        let rows = choices(free, ends.as_deref().unwrap_or("tomorrow"));
        let choice = one_of("team-invite-for", &rows, Some(self.whom), false, p).on_click(cx.listener(
            |this, at: &usize, _, cx| {
                this.whom = *at;
                cx.notify();
            },
        ));
        v_flex()
            .gap(theme::MD)
            .children(self.warnings(p, cx))
            .child(choice)
            .when(self.whom == 0, |s| s.child(notice(WHOLE_TEAM, p)))
            .children(self.comes_in(p, cx))
            .children(self.refusal.clone().map(|why| refused(why, p)))
            .into_any_element()
    }

    fn open_body(&self, invite: &Invite, stands: Option<String>, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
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
        // Whether anybody came near is of interest while the invite can be used.
        let status = self.data.read(cx).link.as_deref().filter(|_| stands.is_some());
        let reached = status.and_then(|link| link_words::reached(link, unix_now(), &|at| local_time(at as f64)));
        v_flex()
            .gap(theme::MD)
            .children(self.warnings(p, cx))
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
            .when(invite.admit.is_some(), |s| s.child(notice(WHOLE_TEAM, p)))
            .children(self.comes_in(p, cx))
            .child(match stands {
                Some(stands) => v_flex()
                    .w_full()
                    .gap(theme::XS)
                    .child(plain(stands, p))
                    .children(reached.map(|reached| quiet(reached, p)))
                    .into_any_element(),
                None => refused(
                    "This invite has ended. Close it, and make a new one when you need it.",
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
        let (body, foot) = match &self.shown {
            Shown::Loading => (loading(&p), overlay::foot().child(close("Cancel"))),
            Shown::Choose => {
                let free = self.free(cx);
                let body = self.choose_body(free, &p, cx);
                let make = overlay::button("team-invite-make", "Make invite")
                    .primary()
                    .disabled(free <= 0)
                    .on_click(cx.listener(|this, _, _, cx| {
                        let terms = terms(this.whom, this.free(cx));
                        this.ask(Some(terms), cx);
                    }));
                (body, overlay::foot().child(close("Cancel")).child(make))
            }
            Shown::Open(held) => {
                let stands = held.standing(unix_now(), &|at| local_time(at as f64));
                let invite = held.invite.clone();
                let body = self.open_body(&invite, stands, &p, cx);
                let end = overlay::button("team-invite-close", "End this invite")
                    .loading(self.closing)
                    .disabled(self.closing)
                    .on_click(cx.listener(|this, _, window, cx| this.close_invite(window, cx)));
                let foot = overlay::foot()
                    .child(end)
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
    use crate::api::team::Member;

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
    fn an_invite_for_the_team_has_every_free_place_and_one_for_a_person_asks_the_admin() {
        let team = terms(0, 9);
        assert_eq!(
            (team.uses, team.minutes, team.admit),
            (Some(9), Some(1440), Some("participant"))
        );
        // The one the engine makes by itself: once, 10 minutes, and the admin decides.
        assert_eq!(terms(1, 9).body(), serde_json::json!({}));
        let rows = choices(9, "tomorrow, 14:02");
        assert_eq!(
            rows[0].1,
            "For 9 people until tomorrow, 14:02. Who has the link and the code comes in as a participant."
        );
        assert!(
            choices(1, "tomorrow, 14:02")[0]
                .1
                .starts_with("For 1 more person until")
        );
        assert!(rows[1].1.contains("You let the person in."));
    }

    #[test]
    fn the_free_places_are_the_engines_or_what_twelve_leave() {
        let member = |left: bool| Member {
            left,
            ..Default::default()
        };
        let three = Workspace {
            members: vec![member(false), member(false), member(false), member(true)],
            ..Default::default()
        };
        assert_eq!(free_places(Some(4), Some(&three)), 4);
        assert_eq!(free_places(None, Some(&three)), 9);
        assert_eq!(free_places(None, None), 11);
        assert_eq!(free_places(Some(-1), None), 0);
    }

    #[test]
    fn an_open_invite_says_who_came_and_when_it_ends() {
        let local = |at: i64| {
            let day = at.div_euclid(86_400);
            Some(crate::ui::widgets::LocalTime {
                year: 2026,
                month: 12,
                day: 1 + day as u32,
                hour: (at.rem_euclid(86_400) / 3_600) as u32,
                minute: (at.rem_euclid(3_600) / 60) as u32,
                second: 0,
            })
        };
        let invite = |used: i64, left: i64, admit: Option<&str>| Invite {
            expires_at: "1970-01-02T14:02:00Z".into(),
            uses: used + left,
            uses_left: left,
            used,
            admit: admit.map(str::to_string),
            ..Default::default()
        };
        let say = |invite: &Invite, now: i64| standing(invite, now, &local);
        let team = Some("participant");
        assert_eq!(
            say(&invite(3, 6, team), 50_000).as_deref(),
            Some("3 joined so far. It ends tomorrow, 14:02.")
        );
        assert_eq!(
            say(&invite(0, 9, team), 90_000).as_deref(),
            Some("Nobody joined yet. It ends at 14:02.")
        );
        assert_eq!(
            say(&invite(0, 1, None), 136_500).as_deref(),
            Some("It works once, and you let the person in. It ends at 14:02.")
        );
        // It is over: its time, or its last place.
        assert_eq!(say(&invite(3, 6, team), 200_000), None);
        assert_eq!(say(&invite(9, 0, team), 50_000), None);
    }

    #[test]
    fn an_invite_that_was_used_or_ended_elsewhere_says_so() {
        let listed = |ends: &str, used: i64| InviteState {
            open: true,
            expires_at: ends.into(),
            uses: 11,
            uses_left: 11 - used,
            used,
            admit: Some("participant".into()),
        };
        let ends = "1970-01-02T14:02:00Z";
        let mut held = Held {
            invite: Invite {
                expires_at: ends.into(),
                uses: 11,
                uses_left: 11,
                admit: Some("participant".into()),
                ..Default::default()
            },
            ..Default::default()
        };
        let says = |held: &Held| held.standing(50_000, &|_| None);
        // The answer that is here is from before the invite was made: nothing ended.
        held.follow(None);
        held.follow(Some(&listed("1970-01-01T10:00:00Z", 3)));
        assert_eq!(says(&held).as_deref(), Some("Nobody joined yet. It ends by itself."));
        held.follow(Some(&listed(ends, 2)));
        assert_eq!(says(&held).as_deref(), Some("2 joined so far. It ends by itself."));
        // It was used up or ended: the workspace has none, or another one.
        held.follow(None);
        assert_eq!(says(&held), None);
        // Somebody left, and the engine gave the place back.
        held.follow(Some(&listed(ends, 1)));
        assert!(says(&held).is_some());
        held.follow(Some(&listed("1970-01-03T08:00:00Z", 0)));
        assert_eq!(says(&held), None);
    }

    #[test]
    fn who_can_come_in_is_said_before_and_while_the_invite_is_open() {
        assert_eq!(TWO_WAYS, "Send the link and the code in two different ways.");
        assert_eq!(
            WHOLE_TEAM,
            "Anybody on your network with this link and code can join and see the code."
        );
    }
}
