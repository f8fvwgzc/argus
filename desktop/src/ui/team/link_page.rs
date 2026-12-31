//! Settings > Team link: the link from this computer to the teammates' computers.
//!
//! ```text
//!  Team link                                                        ( on )
//!  While it is on, teammates on this network reach Argus on one port.
//!  ● Listening on 192.168.1.24:8788
//!  Address   The link listens on this one address.     [192.168.1.24 · LAN ▾]
//!  Port      UDP. 8788 unless another program has it.         [8788] [Save]
//!  Name of this computer                              [Mac of Saraa] [Save]
//!  Fingerprint   81c4 e02b 97d3 5a6f …                               [copy]
//!
//!  WORKSPACES
//!  cart-demo    shop-mono · Participant · 3 members, 2 online       [Leave]
//!
//!  WHAT LEAVES THIS COMPUTER      a few plain lines
//!  IDENTITY                       Reset identity…
//! ```
//!
//! Over all of it stands what keeps the others from reaching this computer (its firewall), and,
//! while it is in a network that was never chosen here, a button for each address it has there.
//!
//! The page reads `GET team` through [`TeamData`], which asks every two seconds while the page
//! shows. Each control sends one `POST team` with the one thing it changes; what the engine
//! refuses stands under the control it is about, in the engine's words, and what was typed
//! stays. The link is off until its switch is turned on here, and the switch cannot be turned
//! on before an address is chosen: the link listens on one address and never on all of them.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, Focusable as _, FontWeight, IntoElement, ParentElement as _,
    Render, SharedString, Styled as _, Subscription, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::menu::DropdownMenu as _;
use gpui_component::skeleton::Skeleton;
use gpui_component::switch::Switch;
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};

use super::calls;
use super::data::{TeamData, leave_key};
use super::dialogs::{self, Ask};
use super::{core_words, link_words, page, words};
use crate::api::team::{Address, LinkPatch, TeamLink, WorkspaceRow};
use crate::api::{ApiError, OLDER_ENGINE};
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::prompts::copy_chip;
use crate::ui::settings::{group, setting_row};
use crate::ui::widgets::{self, DotState, Tone};

/// What the switch says while the link can be turned on.
pub const SWITCH_HINT: &str = "While it is on, teammates on this network reach Argus on one UDP port. Nothing else of \
                               this computer is open to them.";
/// Why the switch cannot be turned on: no address is chosen.
pub const NO_ADDRESS: &str = "Choose an address first. The link listens on one address, never on all of them.";
/// Why the switch cannot be turned on: there is no address to choose.
pub const NO_ADDRESSES: &str = "This computer has no address on a local network or a VPN. Connect it to one first.";
/// What the name of this computer is for. Who made a workspace with 0.8.0 typed no name there:
/// this one stands for the person.
pub const NAME_HELP: &str =
    "Teammates see it when this computer asks to join, and as your name in a workspace where you typed none.";
/// What leaves this computer while the link is on, and what never does.
pub const LEAVES: [&str; 3] = [
    "Your name here, your branch names, worktree folder names and the names of your changed files go to the members \
     of your workspaces.",
    "So do your messages, the answers of your agent, the branches you share, the commits of the workspace's branches, \
     and what you change in your copies of them.",
    "Your keys, provider settings, chats and prompts are never sent. Other changes you have not committed are sent only \
     while \"Show my open changes to members\" is on in a workspace. An answer of your agent can quote what it read.",
];
/// What is said about it: what goes to the members, then what never does. With an engine that
/// lets agents of members work here, that is among it.
fn leaves(link: &TeamLink) -> Vec<&'static str> {
    let [names, texts, never] = LEAVES;
    let guests = link.knows_guests().then_some(core_words::LEAVES);
    [names, texts].into_iter().chain(guests).chain([never]).collect()
}

/// What a new identity means.
pub const RESET_HINT: &str =
    "A new fingerprint for this computer. It leaves every workspace. Teammates are told only while they are connected.";

/// The state of the link in one line: the dot, the words, and whether they say a failure.
pub fn status_line(link: &TeamLink) -> (DotState, String, Tone) {
    let error = link.error.as_deref().map(str::trim).filter(|e| !e.is_empty());
    match (link.on, link.listening, error) {
        (false, ..) => (DotState::Idle, "Off".into(), Tone::Dim),
        (true, _, Some(error)) => (DotState::Down, error.to_string(), Tone::Bad),
        (true, true, None) => {
            let at = match link.address.as_deref().filter(|a| !a.is_empty()) {
                Some(address) => format!("{address}:{}", link.port),
                None => format!("port {}", link.port),
            };
            (DotState::Up, format!("Listening on {at}"), Tone::Neutral)
        }
        (true, false, None) => (DotState::Unknown, "On, and not listening yet".into(), Tone::Dim),
    }
}

/// The addresses the link can listen on: those that have one.
pub fn choices(link: &TeamLink) -> Vec<&Address> {
    link.addresses.iter().filter(|a| !a.ip.trim().is_empty()).collect()
}

/// What an address is, as its label says it.
pub fn kind_label(kind: &str) -> &str {
    match kind {
        "lan" => "LAN",
        "vpn" => "VPN",
        "loopback" => "this computer only",
        other => other,
    }
}

/// An address in the select: "192.168.1.24 · LAN".
pub fn address_label(address: &Address) -> String {
    match kind_label(&address.kind) {
        "" => address.ip.clone(),
        kind => format!("{} · {kind}", address.ip),
    }
}

/// What the select says: the chosen address, or that none is.
pub fn chosen_label(link: &TeamLink) -> String {
    let chosen = link.address.as_deref().filter(|a| !a.is_empty());
    match chosen {
        None => "Choose an address".into(),
        Some(ip) => {
            let known = link.addresses.iter().find(|a| a.ip == ip);
            known.map_or_else(|| ip.to_string(), address_label)
        }
    }
}

/// Why the switch cannot be turned on, when it cannot.
pub fn cannot_turn_on(link: &TeamLink) -> Option<&'static str> {
    if link.on || link.address.as_deref().is_some_and(|a| !a.is_empty()) {
        return None;
    }
    Some(if choices(link).is_empty() {
        NO_ADDRESSES
    } else {
        NO_ADDRESS
    })
}

/// A typed port as it is sent, or why it is not sent.
pub fn port_of(typed: &str) -> Result<u16, &'static str> {
    match typed.trim().parse::<u32>() {
        Ok(port) if (1024..=65_535).contains(&port) => Ok(port as u16),
        _ => Err("A port is a number from 1024 to 65535."),
    }
}

/// The line under a workspace: its project, the role here, who is there. A workspace this
/// computer was removed from says that in the place of the role and the numbers, which mean
/// nothing there any more; one whose admin left says so beside them.
pub fn workspace_line(row: &WorkspaceRow, project: Option<&str>) -> String {
    let project = project.unwrap_or("a project that is not listed");
    if row.removed {
        return format!("{project} · The admin removed this computer. Your folders stay here.");
    }
    let members = match row.members {
        1 => "1 member".to_string(),
        n => format!("{n} members"),
    };
    let role = words::role(&row.role);
    match row.closed {
        true => format!("{project} · {role} · the admin left · {members}, {} online", row.online),
        false => format!("{project} · {role} · {members}, {} online", row.online),
    }
}

/// What a control of the page changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    Switch,
    Address,
    Port,
    Name,
    Reset,
}

/// The page.
pub struct LinkPage {
    state: Entity<AppState>,
    data: Entity<TeamData>,
    port: Entity<InputState>,
    name: Entity<InputState>,
    /// The port and the name the fields were filled with last.
    filled: Option<(i64, String)>,
    /// What is on its way, and the switch as it was asked for.
    sent: Option<(What, bool)>,
    /// What the engine refused, under the control it is about.
    refusal: Option<(What, SharedString)>,
    _subscriptions: Vec<Subscription>,
}

impl LinkPage {
    pub fn new(state: Entity<AppState>, data: Entity<TeamData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let port = cx.new(|cx| InputState::new(window, cx).placeholder("8788"));
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Mac of …"));
        let subscriptions = vec![
            cx.observe_in(&data, window, |this, _, window, cx| this.fill(window, cx)),
            cx.subscribe_in(&port, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.save_port(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.save_name(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
        ];
        let mut page = Self {
            state,
            data,
            port,
            name,
            filled: None,
            sent: None,
            refusal: None,
            _subscriptions: subscriptions,
        };
        page.fill(window, cx);
        page
    }

    /// Puts the port and the name of the engine into their fields, when they changed there and
    /// the field is not being written in.
    fn fill(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        let Some(link) = self.data.read(cx).link.clone() else {
            return;
        };
        let now = (link.port, link.device_name.clone());
        if self.filled.as_ref() == Some(&now) {
            return;
        }
        let before = self.filled.replace(now.clone());
        let stale =
            |field: &Entity<InputState>, window: &Window, cx: &App| !field.read(cx).focus_handle(cx).is_focused(window);
        if before.as_ref().map(|b| b.0) != Some(now.0) && stale(&self.port, window, cx) {
            self.port
                .update(cx, |input, cx| input.set_value(now.0.to_string(), window, cx));
        }
        if before.as_ref().map(|b| &b.1) != Some(&now.1) && stale(&self.name, window, cx) {
            self.name.update(cx, |input, cx| input.set_value(now.1, window, cx));
        }
    }

    /// Sends one change of the link. A refusal stands under its control.
    fn send(
        &mut self,
        what: What,
        on: bool,
        call: impl FnOnce(&crate::api::Client) -> Result<TeamLink, ApiError> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.sent.is_some() {
            return;
        }
        (self.sent, self.refusal) = (Some((what, on)), None);
        cx.notify();
        let task = self.state.read(cx).call(cx, call);
        cx.spawn(async move |this, cx| {
            let answer = task.await;
            this.update(cx, |this, cx| {
                this.sent = None;
                match answer {
                    Ok(link) => {
                        if what == What::Reset {
                            let text = "This computer has a new fingerprint and is in no workspace.";
                            this.state.update(cx, |state, cx| state.say(text, Tone::Ok, cx));
                        }
                        this.data.update(cx, |data, cx| data.took(link, cx));
                    }
                    Err(error) => this.refusal = Some((what, plain(&error.to_string()).into())),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn patch(&mut self, what: What, patch: LinkPatch, cx: &mut Context<Self>) {
        let on = patch.on.unwrap_or_default();
        self.send(what, on, move |client| calls::set_link(client, &patch), cx);
    }

    fn save_port(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        match port_of(&self.port.read(cx).value()) {
            Ok(port) => {
                let patch = LinkPatch {
                    port: Some(port),
                    ..Default::default()
                };
                self.patch(What::Port, patch, cx);
            }
            Err(why) => {
                self.refusal = Some((What::Port, why.into()));
                cx.notify();
            }
        }
    }

    fn save_name(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let name = self.name.read(cx).value().trim().to_string();
        if name.is_empty() {
            self.refusal = Some((What::Name, "Give this computer a name.".into()));
            return cx.notify();
        }
        let patch = LinkPatch {
            device_name: Some(name),
            ..Default::default()
        };
        self.patch(What::Name, patch, cx);
    }

    fn refusal(&self, what: What, p: &Palette) -> Option<AnyElement> {
        let (_, why) = self.refusal.as_ref().filter(|(at, _)| *at == what)?;
        Some(
            div()
                .w_full()
                .text_size(theme::CAPTION)
                .text_color(p.bad)
                .child(why.clone())
                .into_any_element(),
        )
    }

    /// A row with what the engine refused under it.
    fn row(&self, what: What, row: AnyElement, p: &Palette) -> AnyElement {
        v_flex()
            .w_full()
            .gap(theme::XS)
            .child(row)
            .children(self.refusal(what, p))
            .into_any_element()
    }

    // ---------------------------------------------------------------- the link

    fn link_group(&self, link: &TeamLink, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let busy = self.sent.is_some();
        let sent = |what: What| self.sent.is_some_and(|(at, _)| at == what);
        // The switch shows what was asked for while the engine answers.
        let on = match self.sent {
            Some((What::Switch, on)) => on,
            _ => link.on,
        };
        let cannot = cannot_turn_on(link);
        let switch = Switch::new("team-link-on")
            .checked(on)
            .disabled(busy || cannot.is_some())
            .accessibility_label("Team link")
            .on_click(cx.listener(|this, on: &bool, _, cx| {
                this.patch(What::Switch, LinkPatch::switch(*on), cx);
            }));
        let hint = cannot.unwrap_or(SWITCH_HINT);
        let (dot, status, tone) = status_line(link);
        let status = h_flex()
            .w_full()
            .min_w_0()
            .gap(theme::SM)
            .child(widgets::state_dot("team-link-state", dot, p))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(tone == Tone::Bad, |s| s.text_color(p.bad))
                    .when(tone == Tone::Dim, |s| s.text_color(p.dim))
                    .font_features(theme::tabular())
                    .child(status),
            )
            .into_any_element();

        let view = cx.entity().downgrade();
        let chosen = link.address.clone().unwrap_or_default();
        let addresses: Vec<(String, String, String)> = choices(link)
            .into_iter()
            .map(|a| (a.ip.clone(), address_label(a), a.name.clone()))
            .collect();
        let none = addresses.is_empty();
        let select = Button::new("team-link-address")
            .label(chosen_label(link))
            .dropdown_caret(true)
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .loading(sent(What::Address))
            .disabled(busy || none)
            .dropdown_menu({
                let p = *p;
                move |menu, _, _| {
                    addresses.iter().fold(menu, |menu, (ip, label, interface)| {
                        let (view, ip, on) = (view.clone(), ip.clone(), *ip == chosen);
                        let lines: Vec<SharedString> = match interface.trim() {
                            "" => Vec::new(),
                            name => vec![format!("The interface {name}").into()],
                        };
                        let item = crate::ui::parts::menu_item(label.clone(), &lines, &p);
                        menu.item(item.checked(on).on_click(move |_, _, cx| {
                            let patch = LinkPatch {
                                address: Some(ip.clone()),
                                ..Default::default()
                            };
                            view.update(cx, |this, cx| this.patch(What::Address, patch, cx)).ok();
                        }))
                    })
                }
            })
            .into_any_element();
        let address_hint = match none {
            true => NO_ADDRESSES,
            false => "The link listens on this one address. Teammates connect to it.",
        };

        let port_changed = self.port.read(cx).value().trim() != link.port.to_string();
        let port = h_flex()
            .gap(theme::SM)
            .child(Input::new(&self.port).small().w(px(96.)))
            .child(
                Button::new("team-link-port-save")
                    .label("Save")
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .loading(sent(What::Port))
                    .disabled(busy || !port_changed)
                    .on_click(cx.listener(|this, _, window, cx| this.save_port(window, cx))),
            )
            .into_any_element();
        let name_changed = self.name.read(cx).value().trim() != link.device_name.trim();
        let name = h_flex()
            .gap(theme::SM)
            .child(Input::new(&self.name).small().w(px(220.)))
            .child(
                Button::new("team-link-name-save")
                    .label("Save")
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .loading(sent(What::Name))
                    .disabled(busy || !name_changed)
                    .on_click(cx.listener(|this, _, window, cx| this.save_name(window, cx))),
            )
            .into_any_element();

        let fingerprint = v_flex()
            .w_full()
            .gap(theme::SM)
            .child(
                v_flex().gap(px(2.)).child(div().child("Fingerprint")).child(
                    div()
                        .text_size(theme::CAPTION)
                        .text_color(p.dim)
                        .child("Who this computer is to the others. A teammate compares it before admitting you."),
                ),
            )
            .child(
                h_flex()
                    .w_full()
                    .min_w_0()
                    .gap(theme::SM)
                    .pl(theme::MD)
                    .pr(theme::XS)
                    .py(theme::XS)
                    .rounded(theme::RADIUS_ROW)
                    .border_1()
                    .border_color(p.hairline)
                    .bg(p.ink_alpha(0.04))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .font_family(theme::mono(cx))
                            .text_size(theme::MONO)
                            .child(words::fingerprint(&link.fingerprint, false)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .child(copy_chip("team-link-fingerprint", &link.fingerprint)),
                    ),
            )
            .into_any_element();

        group(
            None,
            vec![
                self.row(
                    What::Switch,
                    setting_row("Team link", Some(hint.into()), switch.into_any_element(), p),
                    p,
                ),
                status,
                self.row(
                    What::Address,
                    setting_row("Address", Some(address_hint.into()), select, p),
                    p,
                ),
                self.row(
                    What::Port,
                    setting_row(
                        "Port",
                        Some("UDP. 8788, unless another program has it.".into()),
                        port,
                        p,
                    ),
                    p,
                ),
                self.row(
                    What::Name,
                    setting_row("Name of this computer", Some(NAME_HELP.into()), name, p),
                    p,
                ),
                fingerprint,
            ],
            p,
        )
    }

    // ---------------------------------------------------------------- the workspaces

    fn workspaces_group(&self, link: &TeamLink, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        if link.workspaces.is_empty() {
            let none = div()
                .text_color(p.dim)
                .child("No workspace yet. Open Workspaces to make one, or to join one.")
                .into_any_element();
            return group(Some("Workspaces"), vec![none], p);
        }
        let state = self.state.read(cx);
        let rows = link.workspaces.iter().map(|row| {
            let project = state.project(&row.project_id).map(|project| project.name.as_str());
            // That the admin left is said by the workspace itself; `GET team` may not say it.
            let closed = self.data.read(cx).workspace(&row.id).is_some_and(|held| held.closed);
            let row = &WorkspaceRow {
                closed: row.closed || closed,
                ..row.clone()
            };
            let ask = Ask::Leave {
                workspace: row.id.clone(),
                name: row.name.clone(),
            };
            let data = self.data.clone();
            let leave = Button::new(SharedString::from(format!("team-link-leave-{}", row.id)))
                .label("Leave")
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .loading(self.data.read(cx).is_busy(&leave_key(&row.id)))
                .on_click(move |_, window, cx| dialogs::open(ask.clone(), &data, window, cx));
            h_flex()
                .w_full()
                .min_h(px(28.))
                .gap(theme::LG)
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.))
                        .child(div().font_weight(FontWeight::MEDIUM).truncate().child(row.name.clone()))
                        .child(
                            div()
                                .truncate()
                                .text_size(theme::CAPTION)
                                .text_color(p.dim)
                                .child(workspace_line(row, project)),
                        ),
                )
                .child(div().flex_none().child(leave))
                .into_any_element()
        });
        group(Some("Workspaces"), rows.collect(), p)
    }

    fn identity_group(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        let reset = Button::new("team-link-reset")
            .label("Reset identity…")
            .danger()
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .loading(self.sent.is_some_and(|(what, _)| what == What::Reset))
            .disabled(self.sent.is_some())
            .on_click(move |_, window, cx| {
                let view = view.clone();
                dialogs::ask_reset(window, cx, move |_, cx| {
                    view.update(cx, |this, cx| this.send(What::Reset, false, calls::reset_identity, cx))
                        .ok();
                });
            })
            .into_any_element();
        group(
            Some("Identity"),
            vec![self.row(
                What::Reset,
                setting_row("Reset identity", Some(RESET_HINT.into()), reset, p),
                p,
            )],
            p,
        )
    }
}

/// A refusal of the engine in the words of the page: its names of the fields become those of
/// the page, and its code marks go.
fn plain(refusal: &str) -> String {
    let words = [
        ("`port`", "The port"),
        ("`address`", "The address"),
        ("`device_name`", "The name"),
        ("`on`", "The switch"),
    ];
    let named = words.iter().find(|(key, _)| refusal.starts_with(key));
    let text = match named {
        Some((key, name)) => refusal.replacen(key, name, 1),
        None => refusal.to_string(),
    };
    text.replace('`', "")
}

/// The page before the engine answered: its rows as grey shapes.
fn loading(p: &Palette) -> AnyElement {
    let rows = [140., 220., 180., 260.].map(|width| {
        h_flex()
            .w_full()
            .min_h(px(28.))
            .child(Skeleton::new().w(px(width)).h(px(12.)))
            .into_any_element()
    });
    group(None, rows.into(), p)
}

impl Render for LinkPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let (link, error, older) = {
            let data = self.data.read(cx);
            (data.link.clone(), data.error.clone(), data.older)
        };
        if older {
            return widgets::text_banner(Tone::Warn, OLDER_ENGINE, &p);
        }
        let Some(link) = link else {
            return match error {
                Some(error) => {
                    let again = Button::new("team-link-again")
                        .label("Try again")
                        .small()
                        .rounded(theme::RADIUS_BUTTON)
                        .on_click(cx.listener(|this, _, _, cx| this.data.update(cx, |data, cx| data.refresh(cx))));
                    widgets::banner(Tone::Bad, &p)
                        .child(div().flex_1().min_w_0().text_size(theme::CAPTION).child(error))
                        .child(div().flex_none().child(again))
                        .into_any_element()
                }
                None => loading(&p),
            };
        };
        let leaves = leaves(&link)
            .into_iter()
            .map(|line| div().child(line).into_any_element())
            .collect();
        let warnings = link_words::warnings(&link);
        v_flex()
            .w_full()
            .gap(theme::XL)
            .children(page::moved_card(&self.data, &link, &p, cx))
            .children(
                warnings
                    .into_iter()
                    .map(|why| widgets::text_banner(Tone::Warn, why, &p)),
            )
            .child(self.link_group(&link, &p, cx))
            .child(self.workspaces_group(&link, &p, cx))
            .child(group(Some("What leaves this computer"), leaves, &p))
            .child(self.identity_group(&p, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(on: bool, listening: bool, address: Option<&str>, error: Option<&str>) -> TeamLink {
        TeamLink {
            on,
            listening,
            port: 8788,
            address: address.map(str::to_string),
            error: error.map(str::to_string),
            addresses: vec![
                Address {
                    ip: "192.168.1.20".into(),
                    name: "en0".into(),
                    kind: "lan".into(),
                },
                Address {
                    ip: "100.64.0.7".into(),
                    name: "utun4".into(),
                    kind: "vpn".into(),
                },
            ],
            ..Default::default()
        }
    }

    #[test]
    fn the_status_is_one_line_for_each_state_of_the_link() {
        let line = |link: &TeamLink| {
            let (dot, text, tone) = status_line(link);
            (dot, text, tone)
        };
        assert_eq!(
            line(&link(true, true, Some("192.168.1.20"), None)),
            (DotState::Up, "Listening on 192.168.1.20:8788".into(), Tone::Neutral)
        );
        assert_eq!(
            line(&link(false, false, Some("192.168.1.20"), None)),
            (DotState::Idle, "Off".into(), Tone::Dim)
        );
        // Off is off, whatever else the engine remembers.
        assert_eq!(line(&link(false, false, None, Some("Port 8788 is in use."))).1, "Off");
        assert_eq!(
            line(&link(true, false, Some("192.168.1.20"), Some(" Port 8788 is in use. "))),
            (DotState::Down, "Port 8788 is in use.".into(), Tone::Bad)
        );
        assert_eq!(
            line(&link(true, false, Some("192.168.1.20"), Some(" "))).1,
            "On, and not listening yet"
        );
        assert_eq!(line(&link(true, true, None, None)).1, "Listening on port 8788");
    }

    #[test]
    fn the_switch_says_why_it_cannot_turn_on() {
        assert_eq!(cannot_turn_on(&link(false, false, None, None)), Some(NO_ADDRESS));
        assert_eq!(cannot_turn_on(&link(false, false, Some(""), None)), Some(NO_ADDRESS));
        assert_eq!(cannot_turn_on(&link(false, false, Some("192.168.1.20"), None)), None);
        // What is on can always be turned off.
        assert_eq!(cannot_turn_on(&link(true, false, None, None)), None);
        let nowhere = TeamLink {
            addresses: vec![Address::default()],
            ..link(false, false, None, None)
        };
        assert_eq!(cannot_turn_on(&nowhere), Some(NO_ADDRESSES));
        assert!(choices(&nowhere).is_empty());
    }

    #[test]
    fn an_address_is_named_with_what_it_is() {
        let link = link(false, false, Some("100.64.0.7"), None);
        let labels: Vec<String> = choices(&link).into_iter().map(address_label).collect();
        assert_eq!(labels, ["192.168.1.20 · LAN", "100.64.0.7 · VPN"]);
        assert_eq!(chosen_label(&link), "100.64.0.7 · VPN");
        assert_eq!(
            chosen_label(&TeamLink {
                address: None,
                ..link.clone()
            }),
            "Choose an address"
        );
        // An address the list does not have any more is shown as it is.
        assert_eq!(
            chosen_label(&TeamLink {
                address: Some("10.0.0.9".into()),
                ..link
            }),
            "10.0.0.9"
        );
        assert_eq!(kind_label("loopback"), "this computer only");
        assert_eq!(kind_label("later"), "later");
        let bare = Address {
            ip: "10.0.0.9".into(),
            ..Default::default()
        };
        assert_eq!(address_label(&bare), "10.0.0.9");
    }

    #[test]
    fn a_port_is_sent_only_when_it_is_one() {
        assert_eq!(port_of(" 8788 "), Ok(8788));
        assert_eq!(port_of("65535"), Ok(65_535));
        assert_eq!(port_of("1024"), Ok(1024));
        for typed in ["", "80", "1023", "65536", "-1", "87 88", "port"] {
            assert!(port_of(typed).is_err(), "{typed}");
        }
    }

    #[test]
    fn a_workspace_says_its_project_the_role_and_who_is_there() {
        let row = WorkspaceRow {
            role: "participant".into(),
            members: 3,
            online: 2,
            ..Default::default()
        };
        assert_eq!(
            workspace_line(&row, Some("shop-mono")),
            "shop-mono · Participant · 3 members, 2 online"
        );
        let alone = WorkspaceRow {
            role: "admin".into(),
            members: 1,
            online: 1,
            ..Default::default()
        };
        assert_eq!(
            workspace_line(&alone, None),
            "a project that is not listed · Admin · 1 member, 1 online"
        );
        // What became of it stands in the row, as over the page of the workspace.
        let removed = WorkspaceRow {
            removed: true,
            ..row.clone()
        };
        assert_eq!(
            workspace_line(&removed, Some("shop-mono")),
            "shop-mono · The admin removed this computer. Your folders stay here."
        );
        let closed = WorkspaceRow { closed: true, ..row };
        assert_eq!(
            workspace_line(&closed, Some("shop-mono")),
            "shop-mono · Participant · the admin left · 3 members, 2 online"
        );
    }

    #[test]
    fn what_leaves_is_said_in_three_lines_and_names_what_never_does() {
        let all = LEAVES.join(" ");
        for word in [
            "name",
            "branch names",
            "worktree folder names",
            "changed files",
            "your messages",
            "answers of your agent",
            "branches you share",
            "commits of the workspace's branches",
            "what you change in your copies",
            "can quote what it read",
        ] {
            assert!(all.contains(word), "{word}");
        }
        for never in ["keys", "provider settings", "chats", "prompts"] {
            assert!(LEAVES[2].contains(never), "{never}");
        }
        assert!(LEAVES[2].contains("never"));
        // The switch that sends more is named as the menu names it.
        assert!(LEAVES[2].contains(crate::ui::team::page::SHOW_OPEN));
        assert!(RESET_HINT.contains("leaves every workspace"));
        // Agents of members work here only with an engine that knows it.
        assert_eq!(leaves(&TeamLink::default()), LEAVES);
        let guests = TeamLink {
            warnings: Some(Vec::new()),
            ..Default::default()
        };
        assert_eq!(leaves(&guests), [LEAVES[0], LEAVES[1], core_words::LEAVES, LEAVES[2]]);
    }

    #[test]
    fn the_bundle_says_why_argus_asks_for_the_local_network() {
        // macOS asks the user before a program reaches the local network, with these words.
        let script = include_str!("../../../scripts/bundle-macos.sh");
        let line = "<key>NSLocalNetworkUsageDescription</key><string>Argus connects to your teammates' computers \
                    on this network when the team link is on.</string>";
        assert!(script.contains(line));
    }

    #[test]
    fn a_refusal_is_said_in_the_words_of_the_page() {
        assert_eq!(
            plain("`port` must be a number from 1024 to 65535"),
            "The port must be a number from 1024 to 65535"
        );
        assert_eq!(
            plain("`address` is not set: choose the address the link listens on"),
            "The address is not set: choose the address the link listens on"
        );
        assert_eq!(plain("`device_name` is empty"), "The name is empty");
        assert_eq!(plain("the engine said `no`"), "the engine said no");
    }
}
