//! The form that asks to join a workspace, with a link and a code.
//!
//! ```text
//!  Join a workspace                                 then:
//!  Link        [argus-team:…                ]        o Looking for 192.168.1.20…
//!  Code        [K7M2QX  ]                            o Found. Waiting for the admin to let you in.
//!  Your name   [Tomo                        ]          You can close this window.
//!              @tomo is you, @tomo-agent …            Fingerprint of this computer
//!  Address     [192.168.1.21 · LAN v]                 d09b 5f37 …                       [Close]
//!  You choose later what the team sees.
//!                       Cancel   Ask to join
//! ```
//!
//! The address is asked only while the team link is off. After the request went out the dialog
//! says "Looking for 192.168.1.20…" until that computer answered, then that the admin has to
//! let this computer in. While nobody answers it says why, and what the person can do; "Stop"
//! ends the request and gives the form back. Let in, the dialog closes and the chat shows;
//! refused, the form is there again with the reason and what was typed. No repository is asked
//! for: what of this computer the team sees is a choice of its own, in the workspace.

use std::time::Duration;

use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, IntoElement, ParentElement as _, Render,
    SharedString, Styled as _, Window, div, px,
};
use gpui_component::button::ButtonVariants as _;
use gpui_component::dialog::DialogId;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::{Disableable as _, WindowExt as _, h_flex, v_flex};

use super::data::TeamData;
use super::dialogs::{field, fingerprint_box, label, notice, plain_refusal, quiet, refused, refused_field};
use super::form_parts::{self, address_field, link_first, who_you_are};
use super::new_form::first_name;
use super::{calls, link_words, words};
use crate::api::team::{self, JoinAnswer, JoinState, Joining};
use crate::state::{AppState, Rail, WorkspacePart};
use crate::theme::{self, Palette};
use crate::ui::overlay::{self, Width};
use crate::ui::widgets::{self, DotState, Tone, unix_now};

/// What joining alone does not do.
pub const CHOOSE_LATER: &str = "You choose later what the team sees.";

/// A typed code as it is sent: without the spaces and hyphens people put into it, in capitals.
pub fn code_of(typed: &str) -> String {
    typed
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .flat_map(char::to_uppercase)
        .collect()
}

/// After this many seconds of looking for the host the dialog says what may be the matter.
const SILENT_AFTER: i64 = 10;

/// An invite for the whole team lets a computer in as soon as its host was found, and nobody
/// decides anything. After this many seconds without an answer a person has to.
const ASKS_A_PERSON: i64 = 3;

/// What the dialog says while a request to join is under way. Until the host answered (`reached`)
/// it is looked for, and nobody there can see the request. `soon`: it answered a moment ago, and
/// may let this computer in by itself ([`ASKS_A_PERSON`]). An engine that does not say whether
/// it answered leaves only the waiting to be told.
pub fn waiting_words(host: Option<&str>, reached: Option<bool>, soon: bool) -> String {
    let host = host.map(words::host_of).filter(|host| !host.is_empty());
    let host = host.unwrap_or("the other computer");
    match reached {
        Some(false) => format!("Looking for {host}…"),
        Some(true) if soon => "Found. Asking to be let in…".into(),
        Some(true) => "Found. Waiting for the admin to let you in.".into(),
        None => format!("Waiting for {host} to let you in"),
    }
}

/// The sentence under [`waiting_words`]. `silent`: the host was looked for long enough to wonder.
/// Who decides is said once a person has to.
pub fn waiting_note(reached: Option<bool>, silent: bool, soon: bool) -> Option<&'static str> {
    Some(match (reached, silent) {
        (Some(false), false) => "Your request goes to that computer as soon as it answers.",
        (Some(false), true) => "Nobody answers there. Are both computers on one network, and does Argus run there?",
        (Some(true), _) if soon => return None,
        _ => "The admin sees your name, your address and this fingerprint, and decides. Read it to them when they ask.",
    })
}

/// Why the host does not answer, as the engine says it: only while it was not reached.
fn why_silent(joining: Option<&Joining>) -> Option<String> {
    let joining = joining.filter(|joining| joining.reached == Some(false))?;
    let why = joining.hint.as_deref().map(str::trim).filter(|why| !why.is_empty())?;
    Some(why.to_string())
}

/// Why a request to join ended without letting this computer in, in a sentence.
pub fn ended_words(state: &str, why: Option<&str>) -> String {
    let why = why.map(str::trim).filter(|why| !why.is_empty());
    match (state, why) {
        (team::state::REFUSED, None) => "The admin refused.".into(),
        (team::state::REFUSED, Some(why)) => format!("The admin refused. {why}"),
        (_, Some(why)) => why.to_string(),
        (_, None) => "It did not work. Ask for a new invite and try again.".into(),
    }
}

/// How a request to join stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Joined {
    Waiting,
    In,
    /// Refused, or it failed.
    Ended,
}

pub fn joined(state: &str) -> Joined {
    match state {
        team::state::JOINED => Joined::In,
        team::state::REFUSED | team::state::FAILED => Joined::Ended,
        _ => Joined::Waiting,
    }
}

/// A field of the form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JoinField {
    Link,
    Code,
    Name,
    /// Nothing of what was typed: the link is off, the other computer does not answer.
    Whole,
}

/// How the engine's sentences about a request to join begin, and the field each is about. The
/// engine names no field: it says a sentence. A sentence that is not listed stands under the
/// whole form ("The team link is off. Turn it on in Settings first." is about no field, so the
/// word "link" alone decides nothing).
const JOIN_SENTENCES: [(&str, JoinField); 7] = [
    ("This is not an Argus team link", JoinField::Link),
    ("The link is damaged", JoinField::Link),
    ("This link ", JoinField::Link),
    ("This computer is in that workspace", JoinField::Link),
    ("The host did not accept this link", JoinField::Link),
    ("The code ", JoinField::Code),
    ("Type a name", JoinField::Name),
];

/// The field a sentence of the engine is about, by how it begins.
fn field_of(sentence: &str) -> JoinField {
    let sentence = sentence.trim_start();
    let found = JOIN_SENTENCES.iter().find(|(begins, _)| sentence.starts_with(begins));
    found.map_or(JoinField::Whole, |(_, field)| *field)
}

/// The field a refusal of `POST team/join` is shown under. A field name in code marks at its
/// start, which the samples of this app send, names the field too.
fn join_field(refusal: &str) -> JoinField {
    match refused_field(refusal) {
        Some("link") => JoinField::Link,
        Some("code") => JoinField::Code,
        Some("name") => JoinField::Name,
        _ => field_of(refusal),
    }
}

/// The field the end of a request is shown under: a wrong code under the code.
fn ended_field(why: Option<&str>) -> JoinField {
    match why.map(field_of) {
        // A sentence of another engine about the code that begins in another way.
        Some(JoinField::Whole) if why.is_some_and(|why| why.to_lowercase().contains("code")) => JoinField::Code,
        Some(field) => field,
        None => JoinField::Whole,
    }
}

const JOIN_NAMES: [(&str, &str); 3] = [("link", "The link"), ("code", "The code"), ("name", "The name")];

struct JoinForm {
    state: Entity<AppState>,
    data: Entity<TeamData>,
    link: Entity<InputState>,
    code: Entity<InputState>,
    name: Entity<InputState>,
    /// Where the link listens once it is turned on.
    address: Option<String>,
    /// The request is on its way to the engine.
    sent: bool,
    /// The request the engine took, while its answer is waited for, and since when.
    asked: Option<(String, i64)>,
    /// Since when its host is known to have answered.
    found: Option<i64>,
    /// The engine listed it: when it is not in the list any more, somebody stopped it.
    listed: bool,
    /// The workspaces that were listed when it was sent: a new one is the one it led to.
    before: Vec<String>,
    refusal: Option<(JoinField, SharedString)>,
    /// A request went out and ended: the button asks again. A form the engine did not take
    /// (a link that is no invite) was never asked.
    again: bool,
    dialog: Option<DialogId>,
}

/// Opens the form.
pub fn open(data: &Entity<TeamData>, window: &mut Window, cx: &mut App) {
    let state = data.read(cx).app_state().clone();
    let known = data.read(cx).link.clone().unwrap_or_default();
    let data = data.clone();
    let form = cx.new(|cx| {
        let link = cx.new(|cx| InputState::new(window, cx).placeholder("argus-team:…"));
        let code = cx.new(|cx| InputState::new(window, cx).placeholder("6 letters and digits"));
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("What the members see for you")
                .default_value(first_name(&known))
        });
        for input in [&link, &code, &name] {
            cx.observe(input, |_, _, cx| cx.notify()).detach();
            cx.subscribe_in(
                input,
                window,
                |this: &mut JoinForm, _, event: &InputEvent, window, cx| {
                    if let InputEvent::PressEnter { .. } = event {
                        this.ask(window, cx);
                    }
                },
            )
            .detach();
        }
        cx.observe_in(&data, window, |this: &mut JoinForm, _, window, cx| {
            this.follow(window, cx)
        })
        .detach();
        JoinForm {
            state,
            data,
            link,
            code,
            name,
            address: form_parts::first_address(&known),
            sent: false,
            asked: None,
            found: None,
            listed: false,
            before: Vec::new(),
            refusal: None,
            again: false,
            dialog: None,
        }
    });
    let dialog = overlay::open("Join a workspace", Width::Form, &form, window, cx);
    form.update(cx, |form, cx| {
        form.dialog = Some(dialog);
        form.link.update(cx, |input, cx| input.focus(window, cx));
    });
}

/// The workspace a request led to: the one the engine named, else the one that was not listed
/// before.
fn led_to(named: Option<&str>, listed: &[String], before: &[String]) -> Option<String> {
    let named = named.filter(|id| !id.is_empty()).map(str::to_string);
    named.or_else(|| listed.iter().find(|id| !before.contains(id)).cloned())
}

impl JoinForm {
    fn typed(&self, cx: &App) -> (String, String, String) {
        (
            self.link.read(cx).value().trim().to_string(),
            code_of(&self.code.read(cx).value()),
            self.name.read(cx).value().trim().to_string(),
        )
    }

    fn turns_on(&self, cx: &App) -> bool {
        self.data.read(cx).link.as_ref().is_some_and(|link| !link.on)
    }

    fn is_ready(&self, cx: &App) -> bool {
        let (link, code, name) = self.typed(cx);
        let typed = !link.is_empty() && !code.is_empty() && !name.is_empty();
        typed && (!self.turns_on(cx) || self.address.is_some())
    }

    fn listed(&self, cx: &App) -> Vec<String> {
        self.data.read(cx).rows().iter().map(|row| row.id.clone()).collect()
    }

    fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_ready(cx) || self.sent || self.asked.is_some() {
            return;
        }
        let (link, code, name) = self.typed(cx);
        let address = self.address.clone().filter(|_| self.turns_on(cx));
        (self.sent, self.refusal, self.before) = (true, None, self.listed(cx));
        cx.notify();
        let state = self.state.clone();
        let task = state.read(cx).call(cx, move |client| {
            link_first(client, address.as_deref())?;
            calls::join(client, &link, &code, &name)
        });
        let data = self.data.clone();
        cx.spawn_in(window, async move |this, cx| {
            let answer = task.await.map_err(|error| error.to_string());
            data.update(cx, |data, cx| data.refresh(cx));
            let refused = answer.as_ref().err().cloned();
            let shown = this.update_in(cx, |this, window, cx| {
                this.sent = false;
                match answer {
                    Ok(answer) => this.answered(answer, window, cx),
                    Err(why) => {
                        let at = join_field(&why);
                        this.refusal = Some((at, plain_refusal(&why, &JOIN_NAMES).into()));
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

    /// What the engine made of the request. This computer may be in that workspace already:
    /// then the link brought a new address of its admin, and the engine says so.
    fn answered(&mut self, answer: JoinAnswer, window: &mut Window, cx: &mut Context<Self>) {
        let there = answer.workspace.filter(|id| !id.is_empty());
        if let Some(workspace) = there {
            let said = answer.notice.filter(|notice| !notice.trim().is_empty());
            let said = said.unwrap_or_else(|| "You are in this workspace already.".into());
            return self.close_into(Some(workspace), said, window, cx);
        }
        self.took(answer.join, window, cx);
    }

    /// How the request stands: it waits, this computer is in, or it ended.
    fn took(&mut self, join: JoinState, window: &mut Window, cx: &mut Context<Self>) {
        match joined(&join.state) {
            Joined::Waiting => {
                (self.asked, self.found, self.listed) = (Some((join.id, unix_now())), None, false);
                self.draw_after(SILENT_AFTER, cx);
            }
            Joined::In => {
                let workspace = led_to(None, &self.listed(cx), &self.before);
                self.close_into(workspace, "You are in the workspace.".into(), window, cx);
            }
            Joined::Ended => {
                (self.asked, self.again) = (None, true);
                let words = ended_words(&join.state, join.why.as_deref());
                self.refusal = Some((ended_field(join.why.as_deref()), words.into()));
            }
        }
    }

    /// Nothing may change in the answers of the engine until then: the dialog draws itself again
    /// when it has something else to say.
    fn draw_after(&self, seconds: i64, cx: &mut Context<Self>) {
        let wait = cx.background_executor().timer(Duration::from_secs(seconds as u64));
        cx.spawn(async move |this, cx| {
            wait.await;
            this.update(cx, |_, cx| cx.notify()).ok();
        })
        .detach();
    }

    /// Follows the request that waits, as `GET team` lists it.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let Some((id, _)) = self.asked.clone() else { return };
        let joining = self.data.read(cx).link.as_ref();
        let joining = joining.and_then(|link| link.joining.iter().find(|joining| joining.id == id));
        if joining.is_none() && self.listed {
            return self.type_again();
        }
        self.listed = joining.is_some();
        if self.found.is_none() && joining.is_some_and(|joining| joining.reached == Some(true)) {
            self.found = Some(unix_now());
            self.draw_after(ASKS_A_PERSON, cx);
        }
        let found = self.data.read(cx).link.as_ref().and_then(|link| {
            let joining = link.joining.iter().find(|joining| joining.id == id)?;
            Some(JoinState {
                id: joining.id.clone(),
                state: joining.state.clone(),
                why: joining.why.clone(),
            })
        });
        if let Some(join) = found.filter(|join| joined(&join.state) != Joined::Waiting) {
            self.took(join, window, cx);
        }
    }

    /// Back to the form with what was typed: the link may be an old one.
    fn type_again(&mut self) {
        (self.asked, self.again) = (None, true);
    }

    /// Closes the dialog and shows the chat of the workspace, once it is listed.
    fn close_into(&mut self, workspace: Option<String>, said: String, window: &mut Window, cx: &mut Context<Self>) {
        self.asked = None;
        self.state.update(cx, |state, cx| {
            match workspace {
                Some(id) => state.open_workspace(id, WorkspacePart::Chat, cx),
                None => state.select_rail(Rail::Workspaces, cx),
            }
            state.say(said, Tone::Ok, cx);
        });
        if let Some(dialog) = self.dialog {
            window.close_dialog_by_id(dialog, cx);
        }
    }

    fn refusal(&self, at: JoinField) -> Option<SharedString> {
        self.refusal
            .as_ref()
            .filter(|(field, _)| *field == at)
            .map(|(_, why)| why.clone())
    }

    /// The second step: the request is out, and the admin has not answered.
    fn waiting(&self, id: &str, since: i64, p: &Palette, cx: &App) -> AnyElement {
        let data = self.data.read(cx);
        let link = data.link.as_ref();
        let joining = link.and_then(|link| link.joining.iter().find(|joining| joining.id == id));
        let host = joining.map(|joining| joining.host.as_str());
        let reached = joining.and_then(|joining| joining.reached);
        let silent = unix_now() - since >= SILENT_AFTER;
        let soon = self.found.is_none_or(|at| unix_now() - at < ASKS_A_PERSON);
        let why = why_silent(joining);
        // Nobody can see the fingerprint before that computer answers.
        let note = waiting_note(reached, silent, soon).filter(|_| why.is_none());
        let why = why.map(|why| {
            v_flex()
                .w_full()
                .gap(theme::MD)
                .child(notice(why, p))
                .child(quiet(link_words::LOOKS_ON, p))
        });
        let fingerprint = link.map(|link| link.fingerprint.clone()).unwrap_or_default();
        v_flex()
            .gap(theme::MD)
            .child(
                h_flex()
                    .gap(theme::SM)
                    .child(widgets::state_dot("team-join-waiting", DotState::Working, p))
                    .child(
                        div()
                            .text_size(theme::BODY)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.ink)
                            .font_features(theme::tabular())
                            .child(waiting_words(host, reached, soon)),
                    ),
            )
            .children(why)
            .children(note.map(|note| {
                let whole = v_flex()
                    .w_full()
                    .gap(theme::XS)
                    .child(label("Fingerprint of this computer", p))
                    .child(fingerprint_box(&fingerprint, p, cx));
                v_flex().w_full().gap(theme::MD).child(quiet(note, p)).child(whole)
            }))
            .child(quiet(
                "You can close this window. The request goes on, and Workspaces shows how it stands.",
                p,
            ))
            .into_any_element()
    }

    /// The engine can end the request that waits.
    fn can_stop(&self, id: &str, cx: &App) -> bool {
        let link = self.data.read(cx).link.as_ref();
        let joining = link.and_then(|link| link.joining.iter().find(|joining| joining.id == id));
        joining.is_some_and(|joining| joining.can_stop)
    }

    /// Whether the host did not answer for long enough to look at what was typed again.
    fn is_silent(&self, id: &str, since: i64, cx: &App) -> bool {
        let link = self.data.read(cx).link.as_ref();
        let joining = link.and_then(|link| link.joining.iter().find(|joining| joining.id == id));
        joining.and_then(|joining| joining.reached) == Some(false) && unix_now() - since >= SILENT_AFTER
    }
}

impl Render for JoinForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        if let Some((id, since)) = self.asked.clone() {
            let body = self.waiting(&id, since, &p, cx);
            // An engine that cannot end a request leaves it: then only the form comes back.
            let again = (!self.can_stop(&id, cx) && self.is_silent(&id, since, cx)).then(|| {
                overlay::button("team-join-again", "Try again").on_click(cx.listener(|this, _, _, cx| {
                    this.type_again();
                    cx.notify();
                }))
            });
            let stop = self.can_stop(&id, cx).then(|| {
                let id = id.clone();
                overlay::button("team-join-stop", "Stop").on_click(cx.listener(move |this, _, _, cx| {
                    this.data.update(cx, |data, cx| data.stop_joining(&id, cx));
                    this.type_again();
                    cx.notify();
                }))
            });
            let foot = overlay::foot()
                .children(again)
                .children(stop)
                .child(overlay::button("team-join-close", "Close").on_click(|_, window, cx| window.close_dialog(cx)));
            return overlay::inside(body, foot, window);
        }
        let ready = self.is_ready(cx);
        let off = self.turns_on(cx);
        let (_, _, name) = self.typed(cx);
        let again = self.again;
        let mono = theme::mono(cx);
        let view = cx.entity().downgrade();
        let address = off.then(|| {
            let link = self.data.read(cx).link.clone().unwrap_or_default();
            address_field(
                "team-join-address",
                &link,
                self.address.as_deref(),
                self.sent,
                &p,
                move |ip, cx| {
                    view.update(cx, |this, cx| {
                        this.address = Some(ip);
                        cx.notify();
                    })
                    .ok();
                },
            )
        });
        let body = v_flex()
            .gap(theme::MD)
            .child(field(
                "Link",
                div().font_family(mono.clone()).child(Input::new(&self.link)),
                self.refusal(JoinField::Link),
                &p,
            ))
            .child(field(
                "Code",
                div().w(px(200.)).font_family(mono).child(Input::new(&self.code)),
                self.refusal(JoinField::Code),
                &p,
            ))
            .child(
                v_flex()
                    .w_full()
                    .gap(theme::XS)
                    .child(field(
                        "Your name",
                        Input::new(&self.name),
                        self.refusal(JoinField::Name),
                        &p,
                    ))
                    .children(who_you_are(&name).map(|you| quiet(you, &p))),
            )
            .children(address)
            .child(quiet(CHOOSE_LATER, &p))
            .children(self.refusal(JoinField::Whole).map(|why| refused(why, &p)));
        let foot = overlay::foot()
            .child(overlay::cancel("team-join-cancel", self.sent).on_click(|_, window, cx| window.close_dialog(cx)))
            .child(
                overlay::button("team-join-ask", if again { "Ask again" } else { "Ask to join" })
                    .primary()
                    .loading(self.sent)
                    .disabled(!ready || self.sent)
                    .on_click(cx.listener(|this, _, window, cx| this.ask(window, cx))),
            );
        overlay::inside(body, foot, window)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_is_sent_as_its_six_characters() {
        assert_eq!(code_of(" k7m-2qx "), "K7M2QX");
        assert_eq!(code_of("K7M 2QX"), "K7M2QX");
        assert_eq!(code_of("K7M2QX"), "K7M2QX");
        assert_eq!(code_of("  "), "");
    }

    #[test]
    fn the_workspace_a_request_led_to_is_the_new_one() {
        let ids = |ids: &[&str]| ids.iter().map(|id| id.to_string()).collect::<Vec<_>>();
        let before = ids(&["w_demo"]);
        assert_eq!(
            led_to(None, &ids(&["w_demo", "w_shop"]), &before).as_deref(),
            Some("w_shop")
        );
        assert_eq!(led_to(None, &ids(&["w_demo"]), &before), None);
        assert_eq!(led_to(Some("w_demo"), &[], &before).as_deref(), Some("w_demo"));
        assert_eq!(led_to(Some(""), &[], &before), None);
    }

    #[test]
    fn a_request_to_join_says_whom_it_waits_for_and_how_it_ended() {
        let host = Some("192.168.1.20:8788");
        // Nobody can see the request before that computer answered.
        assert_eq!(waiting_words(host, Some(false), true), "Looking for 192.168.1.20…");
        let note = |reached, silent, soon| waiting_note(reached, silent, soon).unwrap_or_default();
        assert!(note(Some(false), false, true).ends_with("as soon as it answers."));
        assert!(note(Some(false), true, true).starts_with("Nobody answers there."));
        // An invite for the whole team lets in at once: that somebody decides is not said yet.
        assert_eq!(waiting_words(host, Some(true), true), "Found. Asking to be let in…");
        assert_eq!(waiting_note(Some(true), false, true), None);
        assert_eq!(
            waiting_words(host, Some(true), false),
            "Found. Waiting for the admin to let you in."
        );
        // An engine that does not say whether the host answered.
        assert_eq!(
            waiting_words(host, None, true),
            "Waiting for 192.168.1.20 to let you in"
        );
        for (reached, soon) in [(Some(true), false), (None, true)] {
            assert!(note(reached, true, soon).starts_with("The admin sees your name"));
        }
        assert_eq!(
            waiting_words(Some(" "), None, true),
            "Waiting for the other computer to let you in"
        );
        assert_eq!(
            waiting_words(None, Some(false), true),
            "Looking for the other computer…"
        );
        assert_eq!(joined("waiting"), Joined::Waiting);
        assert_eq!(joined("joined"), Joined::In);
        assert_eq!(joined("refused"), Joined::Ended);
        assert_eq!(joined("failed"), Joined::Ended);
        // A state of a later engine does not end the wait.
        assert_eq!(joined("later"), Joined::Waiting);
        assert_eq!(ended_words("refused", None), "The admin refused.");
        assert_eq!(
            ended_words("refused", Some("Ask Bat first.")),
            "The admin refused. Ask Bat first."
        );
        assert_eq!(
            ended_words("failed", Some(" The code is not the one of this invite. ")),
            "The code is not the one of this invite."
        );
        assert!(ended_words("failed", None).starts_with("It did not work."));
    }

    #[test]
    fn why_nobody_answers_is_said_only_until_the_host_did() {
        let joining = |reached: Option<bool>, hint: &str| Joining {
            reached,
            hint: Some(hint.into()),
            ..Default::default()
        };
        let why = "No computer answers at 192.168.1.20.";
        assert_eq!(why_silent(Some(&joining(Some(false), why))).as_deref(), Some(why));
        assert_eq!(why_silent(Some(&joining(Some(true), why))), None);
        assert_eq!(why_silent(Some(&joining(Some(false), " "))), None);
        assert_eq!(why_silent(None), None);
    }

    #[test]
    fn a_refusal_stands_under_the_field_it_is_about() {
        assert_eq!(join_field("`link` is not an invite of Argus"), JoinField::Link);
        assert_eq!(join_field("`code` has 6 letters and digits"), JoinField::Code);
        assert_eq!(join_field("`name` is empty"), JoinField::Name);
        assert_eq!(join_field("the team link is off"), JoinField::Whole);
        // The sentences of the engine name no field in code marks: each is placed by how it begins.
        for (sentence, field) in [
            ("The link is damaged. Copy the whole link again.", JoinField::Link),
            (
                "This is not an Argus team link. It starts with argus-team:",
                JoinField::Link,
            ),
            (
                "This link points outside your network. Both computers must be on one Wi-Fi, LAN or VPN.",
                JoinField::Link,
            ),
            ("This link was made on this computer.", JoinField::Link),
            ("This computer is in that workspace already.", JoinField::Link),
            ("The code has 6 letters and digits.", JoinField::Code),
            ("Type a name the others will see.", JoinField::Name),
            // About no field: under the form, also with the word "link" in it.
            ("The team link is off. Turn it on in Settings first.", JoinField::Whole),
        ] {
            assert_eq!(join_field(sentence), field, "{sentence}");
            assert_eq!(
                plain_refusal(sentence, &JOIN_NAMES),
                sentence,
                "said as the engine said it"
            );
        }
        // How a request ended, in the engine's sentences.
        for (why, field) in [
            ("The code is wrong. 4 more tries are left.", JoinField::Code),
            (
                "The code is wrong, and this invite is now void. Ask for another invite.",
                JoinField::Code,
            ),
            (
                "The host did not accept this link. The invite may be used, closed or too old.",
                JoinField::Link,
            ),
            (
                "The host does not answer. Both computers must be on one network, and the host's team link must be \
                 on.",
                JoinField::Whole,
            ),
            ("The workspace is full: 12 members are the most.", JoinField::Whole),
            (
                "The admin did not answer in time. Ask for another invite.",
                JoinField::Whole,
            ),
        ] {
            assert_eq!(ended_field(Some(why)), field, "{why}");
        }
        assert_eq!(
            ended_field(Some("The code is not the one of this invite.")),
            JoinField::Code
        );
        assert_eq!(ended_field(Some("No answer from 192.168.1.52:8788.")), JoinField::Whole);
        assert_eq!(ended_field(None), JoinField::Whole);
    }
}
