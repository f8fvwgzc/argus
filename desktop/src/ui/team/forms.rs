//! The forms of the team: a new workspace, joining one with a link and a code, and letting
//! somebody in.
//!
//! ```text
//!  New workspace           Join a workspace                 Admit to cart-demo
//!  Name [cart-demo   ]     Link      [argus-team:…     ]    Tomo · 192.168.1.31
//!  one quiet line          Code      [K7M2QX]               d09b 5f37 a2e8 4c16 …
//!  Cancel  Make workspace  Your name [Mac of Saraa    ]     (•) Viewer   ( ) Participant
//!                          Project   [shop-mono ▾]          Refuse      Cancel  Admit
//!                          what the members will see
//!                          Cancel  Ask to join
//! ```
//!
//! Joining has a second step in the same dialog: after the request went out it says "Waiting for
//! 192.168.1.20:8788 to admit you" with the fingerprint of this computer, until the admin
//! answered. Let in, the dialog closes; refused, it shows the form again with the reason and
//! what was typed.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::dialog::DialogId;
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::radio::{Radio, RadioGroup};
use gpui_component::{Disableable as _, WindowExt as _, h_flex, v_flex};

use super::calls;
use super::data::TeamData;
use super::dialogs::{field, fingerprint_box, label, notice, plain, plain_refusal, quiet, refused, refused_field};
use crate::api::team::{self, JoinRequest, JoinState};
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::overlay::{self, Width};
use crate::ui::widgets::{self, DotState, Tone};

/// What a new workspace is, under its name.
pub const NEW_NOTE: &str = "This computer becomes its admin: it invites, admits and removes members. Nothing leaves \
                            this computer before somebody is admitted. After that, members see your branch names, \
                            worktree folder names and the names of your changed files; branch names of issues \
                            contain words of the issue's title.";
/// What is said in a new workspace's form while the link is off.
pub const NEW_OFF: &str = "The team link is off. Turn it on in Settings > Team link before you invite somebody.";
/// What the members of a workspace see of who joins: said before the request goes out.
pub const JOIN_NOTICE: &str = "Members see your branch names, worktree folder names and the names of your changed \
                               files. Branch names of issues contain words of the issue's title.";
/// What the admin should do before admitting.
pub const ADMIT_NOTE: &str = "The name is what they typed: it proves nothing. Compare the fingerprint with the one \
                              their Argus shows while it waits, then admit.";
/// The two roles somebody can be let in with, the viewer's first: its name and what it may do.
pub const ROLES: [(&str, &str, &str); 2] = [
    (team::VIEWER, "Viewer", "Reads the channel and sees who works on what."),
    (
        team::PARTICIPANT,
        "Participant",
        "Also posts, shares branches and fetches them.",
    ),
];

/// A typed code as it is sent: without the spaces and hyphens people put into it, in capitals.
pub fn code_of(typed: &str) -> String {
    typed
        .chars()
        .filter(|c| !c.is_whitespace() && *c != '-')
        .flat_map(char::to_uppercase)
        .collect()
}

/// What the dialog says while a request to join waits: for whom.
pub fn waiting_words(host: Option<&str>) -> String {
    match host.map(str::trim).filter(|host| !host.is_empty()) {
        Some(host) => format!("Waiting for {host} to admit you"),
        None => "Waiting for the other computer to admit you".into(),
    }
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

fn button(id: &'static str, label: &'static str) -> Button {
    overlay::button(id, label)
}

// ------------------------------------------------------------------------------------------
// New workspace
// ------------------------------------------------------------------------------------------

struct NewForm {
    data: Entity<TeamData>,
    project: SharedString,
    name: Entity<InputState>,
    sent: bool,
    refusal: Option<SharedString>,
    dialog: Option<DialogId>,
}

/// Opens the form that makes a workspace for `project`.
pub fn open_new(data: &Entity<TeamData>, project: &SharedString, window: &mut Window, cx: &mut App) {
    let state = data.read(cx).app_state().clone();
    let named = state.read(cx).project(project).map(|project| project.name.clone());
    let (data, project) = (data.clone(), project.clone());
    let form = cx.new(|cx| {
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("The name your teammates see")
                .default_value(named.unwrap_or_default())
        });
        cx.observe(&name, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(
            &name,
            window,
            |this: &mut NewForm, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.make(window, cx);
                }
            },
        )
        .detach();
        cx.observe(&data, |_, _, cx| cx.notify()).detach();
        NewForm {
            data,
            project,
            name,
            sent: false,
            refusal: None,
            dialog: None,
        }
    });
    let dialog = overlay::open("New workspace", Width::Form, &form, window, cx);
    form.update(cx, |form, cx| {
        form.dialog = Some(dialog);
        form.name.update(cx, |input, cx| input.focus(window, cx));
    });
}

impl NewForm {
    fn make(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() || self.sent {
            return;
        }
        (self.sent, self.refusal) = (true, None);
        cx.notify();
        let state = self.data.read(cx).app_state().clone();
        let (data, project) = (self.data.clone(), self.project.clone());
        let task = state
            .read(cx)
            .call(cx, move |client| calls::new_workspace(client, &project, &name));
        cx.spawn_in(window, async move |this, cx| {
            let refused = task.await.err().map(|error| error.to_string());
            // Also when the dialog was closed meanwhile: the workspace is there.
            data.update(cx, |data, cx| data.refresh(cx));
            let shown = this.update_in(cx, |this, window, cx| {
                match refused.clone() {
                    None => {
                        if let Some(dialog) = this.dialog {
                            window.close_dialog_by_id(dialog, cx);
                        }
                    }
                    Some(why) => {
                        let why = plain_refusal(&why, &[("name", "The name"), ("project_id", "The project")]);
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

impl Render for NewForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let empty = self.name.read(cx).value().trim().is_empty();
        let off = self.data.read(cx).link.as_ref().is_some_and(|link| !link.on);
        let body = v_flex()
            .gap(theme::MD)
            .child(field("Name", Input::new(&self.name), self.refusal.clone(), &p))
            .child(quiet(NEW_NOTE, &p))
            .when(off, |body| body.child(notice(NEW_OFF, &p)));
        let foot = overlay::foot()
            .child(overlay::cancel("team-new-cancel", self.sent).on_click(|_, window, cx| window.close_dialog(cx)))
            .child(
                button("team-new-make", "Make workspace")
                    .primary()
                    .loading(self.sent)
                    .disabled(empty || self.sent)
                    .on_click(cx.listener(|this, _, window, cx| this.make(window, cx))),
            );
        overlay::inside(body, foot, window)
    }
}

// ------------------------------------------------------------------------------------------
// Join
// ------------------------------------------------------------------------------------------

/// A field of the join form.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum JoinField {
    Link,
    Code,
    Name,
    Project,
    /// Nothing of what was typed: the link is off, the other computer does not answer.
    Whole,
}

/// How the engine's sentences about a request to join begin, and the field each is about. The
/// engine names no field: it says a sentence. A sentence that is not listed stands under the
/// whole form ("The team link is off. Turn it on in Settings first." is about no field, so the
/// word "link" alone decides nothing).
const JOIN_SENTENCES: [(&str, JoinField); 11] = [
    ("This is not an Argus team link", JoinField::Link),
    ("The link is damaged", JoinField::Link),
    ("This link ", JoinField::Link),
    ("This computer is in that workspace", JoinField::Link),
    ("The host did not accept this link", JoinField::Link),
    ("The code ", JoinField::Code),
    ("Type a name", JoinField::Name),
    ("There is no such project", JoinField::Project),
    ("This project ", JoinField::Project),
    ("The project's repository", JoinField::Project),
    ("A workspace needs a project", JoinField::Project),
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
        Some("project_id") => JoinField::Project,
        _ => field_of(refusal),
    }
}

/// The field the end of a request is shown under: a wrong code under the code, a project that
/// is not a copy of the workspace's repository under the project.
fn ended_field(why: Option<&str>) -> JoinField {
    match why.map(field_of) {
        // A sentence of another engine about the code that begins in another way.
        Some(JoinField::Whole) if why.is_some_and(|why| why.to_lowercase().contains("code")) => JoinField::Code,
        Some(field) => field,
        None => JoinField::Whole,
    }
}

const JOIN_NAMES: [(&str, &str); 4] = [
    ("link", "The link"),
    ("code", "The code"),
    ("name", "The name"),
    ("project_id", "The project"),
];

struct JoinForm {
    state: Entity<AppState>,
    data: Entity<TeamData>,
    link: Entity<InputState>,
    code: Entity<InputState>,
    name: Entity<InputState>,
    project: SharedString,
    /// The request is on its way to the engine.
    sent: bool,
    /// The request the engine took, while its answer is waited for.
    asked: Option<String>,
    refusal: Option<(JoinField, SharedString)>,
    /// A request went out and ended: the button asks again. A form the engine did not take
    /// (a link that is no invite) was never asked.
    again: bool,
    dialog: Option<DialogId>,
}

/// Opens the form that asks to join a workspace, for `project`.
pub fn open_join(data: &Entity<TeamData>, project: &SharedString, window: &mut Window, cx: &mut App) {
    let state = data.read(cx).app_state().clone();
    let device = data
        .read(cx)
        .link
        .as_ref()
        .map(|link| link.device_name.clone())
        .unwrap_or_default();
    let (data, project) = (data.clone(), project.clone());
    let form = cx.new(|cx| {
        let link = cx.new(|cx| InputState::new(window, cx).placeholder("argus-team:…"));
        let code = cx.new(|cx| InputState::new(window, cx).placeholder("6 letters and digits"));
        let name = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("What the members see for you")
                .default_value(device)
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
            project,
            sent: false,
            asked: None,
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

impl JoinForm {
    fn typed(&self, cx: &App) -> (String, String, String) {
        (
            self.link.read(cx).value().trim().to_string(),
            code_of(&self.code.read(cx).value()),
            self.name.read(cx).value().trim().to_string(),
        )
    }

    fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (link, code, name) = self.typed(cx);
        if link.is_empty() || code.is_empty() || name.is_empty() || self.sent || self.asked.is_some() {
            return;
        }
        (self.sent, self.refusal) = (true, None);
        cx.notify();
        let (state, data, project) = (self.state.clone(), self.data.clone(), self.project.clone());
        let task = state
            .read(cx)
            .call(cx, move |client| calls::join(client, &link, &code, &name, &project));
        cx.spawn_in(window, async move |this, cx| {
            let answer = task.await.map(|answer| answer.join).map_err(|error| error.to_string());
            data.update(cx, |data, cx| data.refresh(cx));
            let refused = answer.as_ref().err().cloned();
            let shown = this.update_in(cx, |this, window, cx| {
                this.sent = false;
                match answer {
                    Ok(join) => this.took(join, window, cx),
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

    /// What the engine made of the request: it waits, it is in already, or it ended.
    fn took(&mut self, join: JoinState, window: &mut Window, cx: &mut Context<Self>) {
        match joined(&join.state) {
            Joined::Waiting => self.asked = Some(join.id),
            Joined::In => self.close_as_member(window, cx),
            Joined::Ended => {
                (self.asked, self.again) = (None, true);
                let words = ended_words(&join.state, join.why.as_deref());
                self.refusal = Some((ended_field(join.why.as_deref()), words.into()));
            }
        }
    }

    /// Follows the request that waits, as `GET team` lists it.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let Some(id) = self.asked.clone() else { return };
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

    fn close_as_member(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.asked = None;
        self.state
            .update(cx, |state, cx| state.say("You are in the workspace.", Tone::Ok, cx));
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

    /// The button that names the project, and opens to the others that have no workspace.
    fn project_select(&self, cx: &mut Context<Self>) -> AnyElement {
        let state = self.state.read(cx);
        let data = self.data.read(cx);
        let projects: Vec<(SharedString, String)> = state
            .projects_sorted()
            .into_iter()
            .filter(|project| project.id == self.project.as_ref() || data.row_of(&project.id).is_none())
            .map(|project| (SharedString::from(project.id.clone()), project.name.clone()))
            .collect();
        let chosen = self.project.clone();
        let name = projects
            .iter()
            .find(|(id, _)| *id == chosen)
            .map_or_else(|| "Pick a project".to_string(), |(_, name)| name.clone());
        let view = cx.entity().downgrade();
        Button::new("team-join-project")
            .label(name)
            .dropdown_caret(true)
            .rounded(theme::RADIUS_BUTTON)
            .disabled(self.sent)
            .dropdown_menu(move |menu, _, _| {
                projects.iter().fold(menu, |menu, (id, name)| {
                    let (view, id) = (view.clone(), id.clone());
                    menu.item(
                        PopupMenuItem::new(name.clone())
                            .checked(id == chosen)
                            .on_click(move |_, _, cx| {
                                let id = id.clone();
                                view.update(cx, |this, cx| {
                                    this.project = id;
                                    cx.notify();
                                })
                                .ok();
                            }),
                    )
                })
            })
            .into_any_element()
    }

    /// The second step: the request is out, and the admin has not answered.
    fn waiting(&self, id: &str, p: &Palette, cx: &App) -> AnyElement {
        let data = self.data.read(cx);
        let link = data.link.as_ref();
        let joining = link.and_then(|link| link.joining.iter().find(|joining| joining.id == id));
        let host = joining.map(|joining| joining.host.as_str());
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
                            .child(waiting_words(host)),
                    ),
            )
            .child(quiet(
                "The admin sees your name, your address and the fingerprint of this computer, and decides. Read \
                 the fingerprint to them when they ask:",
                p,
            ))
            .child(fingerprint_box(&fingerprint, p, cx))
            .child(quiet(
                "You can close this window. The request waits, and the Team page shows how it stands.",
                p,
            ))
            .into_any_element()
    }
}

impl Render for JoinForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        if let Some(id) = self.asked.clone() {
            let body = self.waiting(&id, &p, cx);
            let foot = overlay::foot()
                .child(button("team-join-close", "Close").on_click(|_, window, cx| window.close_dialog(cx)));
            return overlay::inside(body, foot, window);
        }
        let (link, code, name) = self.typed(cx);
        let nothing = link.is_empty() || code.is_empty() || name.is_empty();
        let again = self.again;
        let mono = theme::mono(cx);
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
            .child(field(
                "Your name",
                Input::new(&self.name),
                self.refusal(JoinField::Name),
                &p,
            ))
            .child(
                v_flex()
                    .w_full()
                    .gap(theme::XS)
                    .child(label("Project on this computer", &p))
                    .child(h_flex().child(self.project_select(cx)))
                    .children(self.refusal(JoinField::Project).map(|why| refused(why, &p))),
            )
            .child(notice(JOIN_NOTICE, &p))
            .children(self.refusal(JoinField::Whole).map(|why| refused(why, &p)));
        let foot = overlay::foot()
            .child(overlay::cancel("team-join-cancel", self.sent).on_click(|_, window, cx| window.close_dialog(cx)))
            .child(
                button("team-join-ask", if again { "Ask again" } else { "Ask to join" })
                    .primary()
                    .loading(self.sent)
                    .disabled(nothing || self.sent)
                    .on_click(cx.listener(|this, _, window, cx| this.ask(window, cx))),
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
            role: 0,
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
        let hover = p.hover;
        let rows = ROLES.iter().enumerate().map(|(at, (_, name, text))| {
            let chosen = at == self.role;
            Radio::new(SharedString::from(format!("team-admit-role-{at}")))
                .accessibility_label(*name)
                .aria_description(*text)
                .w_full()
                .min_h(px(36.))
                .px(theme::MD)
                .py(theme::SM)
                .rounded(theme::RADIUS_ROW)
                .cursor_pointer()
                .when(chosen, |s| s.bg(p.list_active))
                .when(!chosen, |s| s.hover(move |s| s.bg(hover)))
                .child(div().text_size(theme::MESSAGE).child(*name))
                .child(div().text_size(theme::LABEL).text_color(p.dim).child(*text))
        });
        RadioGroup::vertical("team-admit-role")
            .gap(px(2.))
            .selected_index(Some(self.role))
            .disabled(self.sent.is_some())
            .children(rows)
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
    fn a_code_is_sent_as_its_six_characters() {
        assert_eq!(code_of(" k7m-2qx "), "K7M2QX");
        assert_eq!(code_of("K7M 2QX"), "K7M2QX");
        assert_eq!(code_of("K7M2QX"), "K7M2QX");
        assert_eq!(code_of("  "), "");
    }

    #[test]
    fn a_request_to_join_says_whom_it_waits_for_and_how_it_ended() {
        assert_eq!(
            waiting_words(Some("192.168.1.20:8788")),
            "Waiting for 192.168.1.20:8788 to admit you"
        );
        assert_eq!(waiting_words(Some(" ")), "Waiting for the other computer to admit you");
        assert_eq!(waiting_words(None), "Waiting for the other computer to admit you");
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
    fn a_refusal_stands_under_the_field_it_is_about() {
        assert_eq!(join_field("`link` is not an invite of Argus"), JoinField::Link);
        assert_eq!(join_field("`code` has 6 letters and digits"), JoinField::Code);
        assert_eq!(join_field("`name` is empty"), JoinField::Name);
        assert_eq!(
            join_field("`project_id`: this project has a workspace already"),
            JoinField::Project
        );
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
            ("There is no such project.", JoinField::Project),
            ("A workspace needs a project with a git repository.", JoinField::Project),
            (
                "This project has a workspace already. Leave it first, or pick another project.",
                JoinField::Project,
            ),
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
                "This project is not a copy of the workspace's repository: it does not have its first commit. Pick \
                 the right project and ask for another invite.",
                JoinField::Project,
            ),
            (
                "The host did not accept this link. The invite may be used, closed or over 10 minutes old.",
                JoinField::Link,
            ),
            (
                "The host does not answer. Both computers must be on one network, and the host's team link must be \
                 on.",
                JoinField::Whole,
            ),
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
        assert_eq!(
            plain_refusal("`project_id`: this project has a workspace already", &JOIN_NAMES),
            "The project: this project has a workspace already"
        );
    }

    #[test]
    fn nobody_is_let_in_as_more_than_a_participant_and_the_viewer_is_first() {
        assert_eq!(ROLES[0].0, team::VIEWER);
        assert_eq!(ROLES[1].0, team::PARTICIPANT);
        assert!(ROLES.iter().all(|(role, ..)| *role != team::ADMIN));
        assert!(JOIN_NOTICE.contains("branch names") && JOIN_NOTICE.contains("issue's title"));
        // Who makes a workspace is told the same as who joins one; the names of folders go too.
        for notice in [NEW_NOTE, JOIN_NOTICE] {
            for told in [
                "branch names",
                "worktree folder names",
                "the names of your changed files",
                "words of the issue's title",
            ] {
                assert!(notice.contains(told), "{told}: {notice}");
            }
        }
        assert!(NEW_NOTE.contains("Nothing leaves this computer before somebody is admitted."));
    }
}
