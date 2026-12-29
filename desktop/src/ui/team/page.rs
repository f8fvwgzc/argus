//! The Team page of a project: its workspace, or the way to one.
//!
//! What it shows follows what the engine said ([`shape`]):
//!
//! | State | The page |
//! |---|---|
//! | no project is chosen | "Pick a project" |
//! | the engine is older than the team link | the sentence every such page has |
//! | no answer yet | a skeleton; an error with "Try again" when the answer did not come |
//! | the project has no workspace | what a workspace is, "New workspace" and "Join with a link"; "The team link is off" while it is; the requests to join that wait |
//! | the project has a workspace | the channel, the drafts of the agents, the message box, and the panel at the right |
//!
//! The channel is a conversation (`ui/chat.rs`): what others said is at the left under their
//! name, what was said here at the right, what Argus wrote down is a slim line, and a pill
//! names the day where it changes. The chat follows its foot only while the reader is there.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{InputEvent, TextareaState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::skeleton::Skeleton;
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};

use super::data::TeamData;
use super::dialogs::{self, Ask};
use super::words::{self, Row};
use super::{calls, panel};
use crate::api::OLDER_ENGINE;
use crate::api::team::{self, Draft, JoinRequest, Joining, TeamLink, Workspace};
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::chat::{Block, ChatView, column};
use crate::ui::overlay::ButtonHeights as _;
use crate::ui::transcript::skeleton;
use crate::ui::widgets::{self, DotState, Tone, local_day_number, local_time, unix_now};
use crate::ui::{composer, icons, parts};

/// Which of its states the page is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Shape {
    /// No project is chosen: a workspace belongs to one.
    NoProject,
    /// The engine does not know the team link.
    Older,
    /// The link was not answered: the error is shown.
    Failed,
    /// Nothing is known yet.
    Loading,
    /// The project has no workspace.
    NoWorkspace,
    /// The project has a workspace whose members are not here yet.
    Opening,
    /// The workspace.
    Workspace,
}

/// The state of the page, from what is known.
pub fn shape(project: bool, older: bool, link: Option<&TeamLink>, failed: bool, row: bool, workspace: bool) -> Shape {
    match (project, link) {
        (false, _) => Shape::NoProject,
        _ if older => Shape::Older,
        (true, None) if failed => Shape::Failed,
        (true, None) => Shape::Loading,
        (true, Some(_)) if !row => Shape::NoWorkspace,
        (true, Some(_)) if workspace => Shape::Workspace,
        (true, Some(_)) => Shape::Opening,
    }
}

/// The rows of the channel as blocks of a conversation. A day line is numbered by its day, a
/// post by its number in the channel: a row keeps its number for good, so the chat only adds.
pub fn blocks(rows: Vec<Row>) -> Vec<Block> {
    let id = |seq: i64| seq.max(0) as u64;
    rows.into_iter()
        .map(|row| match row {
            Row::Day { day, label } => Block::Note {
                id: id(day),
                text: label.into(),
                tone: Tone::Dim,
            },
            Row::Fact { seq, text } => Block::Run {
                id: id(seq),
                text: text.into(),
            },
            Row::Mine { seq, text } => Block::User {
                id: id(seq),
                text: text.into(),
            },
            Row::Said {
                seq,
                who,
                agent,
                when,
                text,
            } => Block::Said {
                id: id(seq),
                who: who.into(),
                agent,
                when: when.into(),
                text: text.into(),
            },
        })
        .collect()
}

/// What stands over the message box while the link does not carry a message.
pub fn link_trouble(link: &TeamLink) -> Option<String> {
    if !link.on {
        return Some("The team link is off. Your teammates do not see this computer, and no post arrives.".into());
    }
    if link.listening {
        return None;
    }
    Some(match link.error.as_deref().map(str::trim).filter(|e| !e.is_empty()) {
        Some(error) => format!("The team link does not listen. {error}"),
        None => "The team link does not listen yet.".into(),
    })
}

/// The line under the message box: who reads a post. Teammates always do; the agents of a
/// teammate do while that teammate lets them read the channel, whatever the same switch is set
/// to on this computer.
pub const WHO_READS: &str = "Your teammates read this, and the agents they let read the channel.";

/// The line of a request to join that this computer sent.
pub fn joining_line(joining: &Joining) -> (DotState, String) {
    let to = match joining.workspace_name.trim() {
        "" => joining.host.clone(),
        name => format!("{name} at {}", joining.host),
    };
    let why = joining.why.as_deref().map(str::trim).filter(|why| !why.is_empty());
    match joining.state.as_str() {
        team::state::WAITING => (DotState::Working, format!("{to} · waiting for the admin")),
        team::state::JOINED => (DotState::Up, format!("{to} · you are in")),
        team::state::REFUSED => (DotState::Down, format!("{to} · the admin refused")),
        team::state::FAILED => (DotState::Down, format!("{to} · {}", why.unwrap_or("it did not work"))),
        other => (DotState::Unknown, format!("{to} · {other}")),
    }
}

/// The Team page.
pub struct TeamView {
    state: Entity<AppState>,
    data: Entity<TeamData>,
    chat: Entity<ChatView>,
    message: Entity<TextareaState>,
    /// What the chat shows: of which workspace, which version of its posts, on which day.
    shown: (Option<String>, u64, i64),
    sending: bool,
    _subscriptions: Vec<Subscription>,
}

impl TeamView {
    pub fn new(state: Entity<AppState>, data: Entity<TeamData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let chat = cx.new(ChatView::new);
        let message = composer::input("Message to the team", window, cx);
        let reader = chat.downgrade();
        data.update(cx, |data, _| {
            data.set_reader(move |cx| reader.upgrade().is_some_and(|chat| chat.read(cx).follows_end()));
        });
        let subscriptions = vec![
            cx.observe(&state, |_, _, cx| cx.notify()),
            cx.observe(&data, |this: &mut Self, _, cx| this.show(cx)),
            cx.subscribe_in(
                &message,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } => this.send(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
        ];
        let mut view = Self {
            state,
            data,
            chat,
            message,
            shown: (None, 0, 0),
            sending: false,
            _subscriptions: subscriptions,
        };
        view.show(cx);
        view
    }

    /// The workspace of the chosen project, once its members are here.
    fn workspace(&self, cx: &App) -> Option<std::sync::Arc<Workspace>> {
        let project = self.state.read(cx).chosen_project()?.clone();
        self.data.read(cx).workspace_of(&project).cloned()
    }

    /// Hands the channel to the chat, when it changed.
    fn show(&mut self, cx: &mut Context<Self>) {
        let now = unix_now();
        let workspace = self.workspace(cx).map(|workspace| workspace.id.clone());
        let data = self.data.read(cx);
        let wanted = (workspace, data.posts_version, local_day_number(now).unwrap_or(0));
        if wanted != self.shown {
            let another = wanted.0 != self.shown.0;
            let rows = match wanted.0 {
                Some(_) => words::rows(&data.posts, now, &|at| local_time(at as f64)),
                None => Vec::new(),
            };
            self.shown = wanted;
            self.chat.update(cx, |chat, cx| {
                if another {
                    chat.clear(cx);
                }
                chat.set_blocks(blocks(rows), cx);
                if another {
                    chat.follow(cx);
                }
            });
        }
        cx.notify();
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = composer::text(&self.message, cx);
        let Some(workspace) = self.workspace(cx).filter(|w| w.takes_part()) else {
            return;
        };
        if text.is_empty() || self.sending {
            return;
        }
        self.sending = true;
        composer::clear(&self.message, window, cx);
        self.chat.update(cx, |chat, cx| chat.follow(cx));
        let (id, words) = (workspace.id.clone(), text.clone());
        let task = self
            .state
            .read(cx)
            .call(cx, move |client| calls::say(client, &id, &words));
        cx.spawn_in(window, async move |this, cx| {
            let answer = task.await;
            this.update_in(cx, |this, window, cx| {
                this.sending = false;
                match answer {
                    Ok(answer) => this.data.update(cx, |data, cx| data.sent(answer.post, cx)),
                    Err(error) => {
                        // Not sent: the words go back into the box, before what was written since.
                        let since = composer::text(&this.message, cx);
                        let back = match since.is_empty() {
                            true => text,
                            false => format!("{text}\n{since}"),
                        };
                        composer::put(&this.message, back, window, cx);
                        this.state
                            .update(cx, |state, cx| state.say(error.to_string(), Tone::Bad, cx));
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn ask(&self, ask: Ask) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
        let data = self.data.clone();
        move |_, window, cx| dialogs::open(ask.clone(), &data, window, cx)
    }

    // ---------------------------------------------------------------- the strip

    /// `workspace`: its id, its name, the role of this computer, and whether the admin removed
    /// this computer from it.
    fn strip(&self, workspace: Option<(&str, &str, &str, bool)>, agents_read: Option<bool>, p: &Palette) -> gpui::Div {
        let Some((id, name, role, removed)) = workspace else {
            return parts::page_strip("Team", parts::PAGE_INSET, p);
        };
        let ask = |ask: Ask| self.ask(ask);
        let invite = (role == team::ADMIN).then(|| {
            parts::head_button("team-invite")
                .icon(parts::head_icon(icons::user_plus()))
                .label("Invite")
                .on_click(ask(Ask::Invite { workspace: id.into() }))
        });
        let share = (role != team::VIEWER && !removed).then(|| {
            parts::head_button("team-share")
                .icon(parts::head_icon(icons::share()))
                .label("Share branch")
                .on_click(ask(Ask::ShareBranch { workspace: id.into() }))
        });
        let (data, workspace, title, palette) = (self.data.clone(), id.to_string(), name.to_string(), *p);
        let menu = parts::icon_button("team-menu", icons::more(), "Members, agents, leave").dropdown_menu({
            move |menu, _, _| {
                let p = palette;
                let item = |label: &'static str, ask: Ask| {
                    let data = data.clone();
                    PopupMenuItem::new(label)
                        .on_click(move |_, window, cx| dialogs::open(ask.clone(), &data, window, cx))
                };
                let menu = menu.item(item(
                    "Members",
                    Ask::Members {
                        workspace: workspace.clone(),
                    },
                ));
                // Known once the workspace itself answered.
                let menu = match agents_read {
                    Some(read) => {
                        let (data, workspace) = (data.clone(), workspace.clone());
                        let lines = ["What your teammates and their agents post goes into the work of your agents."];
                        let item = parts::menu_item("My agents read this workspace", &lines.map(Into::into), &p);
                        menu.item(item.checked(read).on_click(move |_, _, cx| {
                            data.update(cx, |data, cx| data.set_agents_read(&workspace, !read, cx));
                        }))
                    }
                    None => menu,
                };
                menu.separator().item(item(
                    "Leave",
                    Ask::Leave {
                        workspace: workspace.clone(),
                        name: title.clone(),
                    },
                ))
            }
        });
        parts::page_strip(format!("Team / {name}"), parts::PAGE_INSET, p).child(
            h_flex()
                .flex_none()
                .gap(theme::SM)
                .children(invite)
                .children(share)
                .child(menu),
        )
    }

    // ---------------------------------------------------------------- lines over the channel

    /// Somebody asks to join: the name, the address, the fingerprint to compare, and the answer.
    fn join_line(&self, join: &JoinRequest, p: &Palette, cx: &App) -> AnyElement {
        let busy = self.data.read(cx).is_busy(&join.id);
        let (data, id) = (self.data.clone(), join.id.clone());
        let name = match join.name.trim() {
            "" => "Someone",
            name => name,
        };
        widgets::banner(Tone::Warn, p)
            .items_start()
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .child(
                        h_flex()
                            .w_full()
                            .min_w_0()
                            .gap(theme::SM)
                            .text_size(theme::CAPTION)
                            .child(
                                div()
                                    .flex_none()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(p.ink)
                                    .child(format!("{name} wants to join")),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(p.dim)
                                    .font_features(theme::tabular())
                                    .child(join.address.clone()),
                            ),
                    )
                    .child(
                        div()
                            .w_full()
                            .min_w_0()
                            .font_family(theme::mono(cx))
                            .text_size(theme::LABEL)
                            .text_color(p.dim)
                            .child(words::fingerprint(&join.fingerprint, false)),
                    ),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(theme::SM)
                    .child(
                        Button::new(SharedString::from(format!("team-admit-{}", join.id)))
                            .label("Admit…")
                            .primary()
                            .dense()
                            .rounded(theme::RADIUS_BUTTON)
                            .disabled(busy)
                            .on_click(self.ask(Ask::Admit { join: join.id.clone() })),
                    )
                    .child(
                        Button::new(SharedString::from(format!("team-refuse-{}", join.id)))
                            .label("Refuse")
                            .dense()
                            .rounded(theme::RADIUS_BUTTON)
                            .loading(busy)
                            .on_click(move |_, _, cx| data.update(cx, |data, cx| data.refuse(&id, cx))),
                    ),
            )
            .into_any_element()
    }

    /// What became of the workspace: this computer was removed from it (with the way out), or
    /// its admin left.
    fn standing_line(&self, workspace: &Workspace, text: &'static str, p: &Palette) -> AnyElement {
        let leave = workspace.removed.then(|| {
            Button::new("team-standing-leave")
                .label("Leave workspace")
                .dense()
                .rounded(theme::RADIUS_BUTTON)
                .on_click(self.ask(Ask::Leave {
                    workspace: workspace.id.clone(),
                    name: workspace.name.clone(),
                }))
        });
        widgets::banner(Tone::Warn, p)
            .child(div().flex_1().min_w_0().text_size(theme::CAPTION).child(text))
            .children(leave.map(|leave| div().flex_none().child(leave)))
            .into_any_element()
    }

    /// The link does not carry anything: why, and the way to its settings.
    fn link_line(&self, trouble: String, p: &Palette) -> AnyElement {
        widgets::banner(Tone::Warn, p)
            .child(div().flex_1().min_w_0().text_size(theme::CAPTION).child(trouble))
            .child(
                Button::new("team-link-settings")
                    .label("Team link settings")
                    .dense()
                    .rounded(theme::RADIUS_BUTTON)
                    .on_click(self.ask(Ask::LinkSettings)),
            )
            .into_any_element()
    }

    // ---------------------------------------------------------------- the channel

    /// What an agent wants to tell the team: all of it, to post as it is or to drop.
    fn draft(&self, workspace: &Workspace, draft: &Draft, p: &Palette, cx: &App) -> AnyElement {
        let busy = self.data.read(cx).is_busy(&draft.id);
        let answer = |post: bool| {
            let (data, workspace, id) = (self.data.clone(), workspace.id.clone(), draft.id.clone());
            move |_: &gpui::ClickEvent, _: &mut Window, cx: &mut App| {
                data.update(cx, |data, cx| data.answer_draft(&workspace, &id, post, cx));
            }
        };
        let agent = words::agent_name(&draft.agent);
        let about = match draft.issue {
            issue if issue > 0 => format!("{agent} wants to tell the team · issue {issue}"),
            _ => format!("{agent} wants to tell the team"),
        };
        let may = workspace.takes_part();
        v_flex()
            .w_full()
            .min_w_0()
            .mb(theme::SM)
            .px(theme::MD)
            .py(theme::SM)
            .gap(theme::SM)
            .rounded(theme::RADIUS_CARD)
            .border_1()
            .border_color(p.hairline)
            .bg(p.surface)
            .child(
                h_flex()
                    .w_full()
                    .gap(theme::ICON_GAP)
                    .text_size(theme::LABEL)
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(p.dim)
                    .child(icons::dense::bot().size(px(12.)).flex_none())
                    .child(div().min_w_0().truncate().child(about)),
            )
            .child(
                div()
                    .id(SharedString::from(format!("team-draft-text-{}", draft.id)))
                    .w_full()
                    .min_w_0()
                    .max_h(px(160.))
                    .overflow_y_scroll()
                    .text_size(theme::MESSAGE_USER)
                    .line_height(gpui::relative(1.6))
                    .text_color(p.ink)
                    // As it was written: a line of the draft is a line here.
                    .children(
                        draft
                            .text
                            .lines()
                            .map(|line| div().w_full().min_h(px(8.)).child(SharedString::from(line.to_string()))),
                    ),
            )
            .child(
                h_flex()
                    .w_full()
                    .gap(theme::SM)
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(theme::LABEL)
                            .text_color(p.dim)
                            .child(match (may, workspace.removed) {
                                (true, _) => "Nothing is sent until you post it.",
                                (false, true) => "This computer is no longer in the workspace.",
                                (false, false) => "A viewer does not post.",
                            }),
                    )
                    .child(
                        Button::new(SharedString::from(format!("team-draft-drop-{}", draft.id)))
                            .label("Drop")
                            .ghost()
                            .small()
                            .rounded(theme::RADIUS_BUTTON)
                            .disabled(busy)
                            .on_click(answer(false)),
                    )
                    .child(
                        Button::new(SharedString::from(format!("team-draft-post-{}", draft.id)))
                            .label("Post")
                            .primary()
                            .small()
                            .rounded(theme::RADIUS_BUTTON)
                            .loading(busy)
                            .disabled(!may)
                            .on_click(answer(true)),
                    ),
            )
            .into_any_element()
    }

    /// The message box, or why there is none.
    fn composer(&self, workspace: &Workspace, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        if !workspace.takes_part() {
            return column(
                div()
                    .w_full()
                    .mb(theme::LG)
                    .px(theme::MD)
                    .py(theme::MD)
                    .rounded(theme::RADIUS_CARD)
                    .border_1()
                    .border_color(p.hairline)
                    .bg(p.muted)
                    .text_size(theme::CAPTION)
                    .text_color(p.dim)
                    .child(match workspace.removed {
                        true => words::REMOVED_REASON,
                        false => words::VIEWER_REASON,
                    }),
            )
            .into_any_element();
        }
        let send = Button::new("team-send")
            .label("Send")
            .primary()
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .loading(self.sending)
            .disabled(self.sending || composer::text(&self.message, cx).is_empty())
            .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)));
        composer::composer(
            &self.message,
            Some(WHO_READS.into()),
            Vec::new(),
            vec![send.into_any_element()],
            p,
        )
    }

    fn channel(&self, workspace: &Workspace, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let data = self.data.read(cx);
        let error = data.workspace_error.clone();
        let body = if !data.channel_loaded {
            match &error {
                Some(error) => sentence("The channel did not load", error.clone(), p),
                None => skeleton(),
            }
        } else if self.chat.read(cx).is_empty() {
            sentence(
                "Nothing was said yet",
                "What the team says and does shows here.".into(),
                p,
            )
        } else {
            self.chat.clone().into_any_element()
        };
        let drafts: Vec<AnyElement> = workspace
            .drafts
            .iter()
            .map(|draft| self.draft(workspace, draft, p, cx))
            .collect();
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(div().flex_1().min_h_0().child(body))
            .when(!drafts.is_empty(), |s| {
                s.child(column(v_flex().w_full().children(drafts)))
            })
            .child(self.composer(workspace, p, cx))
            .into_any_element()
    }

    // ---------------------------------------------------------------- no workspace

    fn no_workspace(&self, project: &SharedString, link: &TeamLink, p: &Palette, cx: &App) -> AnyElement {
        let buttons = h_flex()
            .gap(theme::SM)
            .child(
                Button::new("team-new")
                    .label("New workspace")
                    .primary()
                    .head()
                    .rounded(theme::RADIUS_BUTTON)
                    .on_click(self.ask(Ask::NewWorkspace {
                        project: project.clone(),
                    })),
            )
            .child(
                Button::new("team-join")
                    .label("Join with a link")
                    .head()
                    .rounded(theme::RADIUS_BUTTON)
                    .on_click(self.ask(Ask::Join {
                        project: project.clone(),
                    })),
            );
        let line = |text: &'static str| {
            div()
                .w_full()
                .text_center()
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child(text)
        };
        let off = (!link.on).then(|| {
            h_flex()
                .w_full()
                .pt(theme::MD)
                .gap(theme::MD)
                .border_t_1()
                .border_color(p.hairline)
                .child(
                    h_flex()
                        .flex_1()
                        .min_w_0()
                        .gap(theme::SM)
                        .child(widgets::state_dot("team-link-off", DotState::Idle, p))
                        .child(
                            div()
                                .min_w_0()
                                .text_size(theme::CAPTION)
                                .text_color(p.ink)
                                .child("The team link is off"),
                        ),
                )
                .child(
                    Button::new("team-link-settings")
                        .label("Team link settings")
                        .dense()
                        .rounded(theme::RADIUS_BUTTON)
                        .on_click(self.ask(Ask::LinkSettings)),
                )
        });
        // Only what still waits, or ended a short time ago, and only for this project when
        // the engine says which project a request was for.
        let asked = words::asked_to_join(&link.joining, project, &self.data.read(cx).ended, unix_now());
        let joining = (!asked.is_empty()).then(|| {
            v_flex()
                .w_full()
                .pt(theme::MD)
                .gap(theme::SM)
                .border_t_1()
                .border_color(p.hairline)
                .child(
                    div()
                        .text_size(theme::LABEL)
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(p.dim)
                        .child("You asked to join"),
                )
                .children(asked.iter().map(|joining| {
                    let (dot, words) = joining_line(joining);
                    h_flex()
                        .w_full()
                        .min_w_0()
                        .gap(theme::SM)
                        .child(widgets::state_dot(
                            SharedString::from(format!("team-joining-{}", joining.id)),
                            dot,
                            p,
                        ))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .text_size(theme::CAPTION)
                                .text_color(p.ink)
                                .child(words),
                        )
                }))
        });
        h_flex()
            .size_full()
            .justify_center()
            .p(theme::XXL)
            .child(
                v_flex()
                    .w_full()
                    .max_w(theme::DIALOG)
                    .p(theme::XXL)
                    .gap(theme::LG)
                    .items_center()
                    .rounded(theme::RADIUS_CARD)
                    .bg(p.surface)
                    .child(
                        h_flex()
                            .flex_none()
                            .size(px(56.))
                            .justify_center()
                            .rounded_full()
                            .bg(p.muted)
                            .child(icons::users().size(px(24.)).text_color(p.dim)),
                    )
                    .child(
                        div()
                            .text_size(theme::BODY)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(p.ink)
                            .child("This project has no workspace"),
                    )
                    .child(
                        v_flex()
                            .w_full()
                            .gap(px(2.))
                            .child(line("A workspace is one project that computers on your network share."))
                            .child(line(
                                "Members see who works on what, talk in one channel and pass branches.",
                            )),
                    )
                    .child(buttons)
                    .children(off)
                    .children(joining),
            )
            .into_any_element()
    }
}

/// A title and a sentence in the middle of the channel.
fn sentence(title: &'static str, text: SharedString, p: &Palette) -> AnyElement {
    v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .gap(theme::XS)
        .p(theme::XXL)
        .child(
            div()
                .text_size(theme::BODY)
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.ink)
                .child(title),
        )
        .child(
            div()
                .max_w(px(360.))
                .text_center()
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child(text),
        )
        .into_any_element()
}

/// The page before the members are here: the channel and the panel as grey shapes.
fn opening(p: &Palette) -> AnyElement {
    let rows = (0..3).map(|_| {
        v_flex()
            .px(parts::LIST_INSET)
            .py(theme::SM)
            .gap(theme::SM)
            .child(Skeleton::new().w(px(140.)).h(px(12.)))
            .child(Skeleton::new().w(px(220.)).h(px(10.)))
    });
    h_flex()
        .size_full()
        .items_start()
        .child(div().flex_1().min_w_0().child(skeleton()))
        .child(
            v_flex()
                .flex_none()
                .w(theme::SHEET_NARROW)
                .h_full()
                .pt(theme::LG)
                .border_l_1()
                .border_color(p.hairline)
                .children(rows),
        )
        .into_any_element()
}

impl Render for TeamView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let project = self.state.read(cx).chosen_project().cloned();
        let data = self.data.read(cx);
        let link = data.link.clone();
        let row = project.as_ref().and_then(|project| data.row_of(project).cloned());
        let workspace = self.workspace(cx);
        let failed = data.error.clone();
        let shape = shape(
            project.is_some(),
            data.older,
            link.as_deref(),
            failed.is_some(),
            row.is_some(),
            workspace.is_some(),
        );
        let named = match (&workspace, &row) {
            (Some(w), _) => Some((w.id.clone(), w.name.clone(), w.role.clone(), w.removed)),
            (None, Some(row)) => Some((row.id.clone(), row.name.clone(), row.role.clone(), row.removed)),
            _ => None,
        };
        let named = named.filter(|_| matches!(shape, Shape::Workspace | Shape::Opening));
        let strip = self.strip(
            named
                .as_ref()
                .map(|(id, name, role, removed)| (id.as_str(), name.as_str(), role.as_str(), *removed)),
            workspace.as_ref().map(|workspace| workspace.agents_read),
            &p,
        );
        let mut lines: Vec<AnyElement> = Vec::new();
        let body = match (shape, &link, &workspace, &project) {
            (Shape::NoProject, ..) => parts::empty_card(
                icons::users(),
                "Pick a project",
                "A workspace belongs to one project. Choose a project in the sidebar to see its team.",
                None,
                &p,
            ),
            (Shape::Older, ..) => parts::empty_card(icons::users(), "Team is not here yet", OLDER_ENGINE, None, &p),
            (Shape::Failed, ..) => {
                let retry = Button::new("team-retry")
                    .label("Try again")
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .on_click(cx.listener(|this, _, _, cx| this.data.update(cx, |data, cx| data.refresh(cx))))
                    .into_any_element();
                let why = failed.clone().unwrap_or_default();
                parts::empty_card(icons::users(), "The team did not load", why, Some(retry), &p)
            }
            (Shape::NoWorkspace, Some(link), _, Some(project)) => self.no_workspace(project, link, &p, cx),
            (Shape::Workspace, Some(link), Some(workspace), _) => {
                let standing = words::standing(workspace.removed, workspace.closed);
                lines.extend(standing.map(|text| self.standing_line(workspace, text, &p)));
                if workspace.is_admin() {
                    let asks = link.joins.iter().filter(|join| join.workspace == workspace.id);
                    lines.extend(asks.map(|join| self.join_line(join, &p, cx)));
                }
                lines.extend(link_trouble(link).map(|trouble| self.link_line(trouble, &p)));
                h_flex()
                    .size_full()
                    .items_start()
                    .child(self.channel(workspace, &p, cx))
                    .child(panel::panel(workspace, link.listening, &self.data, unix_now(), &p, cx))
                    .into_any_element()
            }
            (Shape::Opening, ..) => match self.data.read(cx).workspace_error.clone() {
                Some(error) => sentence("The workspace did not load", error, &p),
                None => opening(&p),
            },
            _ => opening(&p),
        };
        v_flex()
            .size_full()
            .child(strip)
            .when(!lines.is_empty(), |s| {
                s.child(
                    v_flex()
                        .w_full()
                        .flex_none()
                        .px(parts::PAGE_INSET)
                        .py(theme::SM)
                        .gap(theme::SM)
                        .border_b_1()
                        .border_color(p.hairline)
                        .children(lines),
                )
            })
            .child(div().flex_1().min_h_0().child(body))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_has_one_state_for_what_is_known() {
        let link = TeamLink::default();
        let some = Some(&link);
        assert_eq!(shape(false, false, some, false, true, true), Shape::NoProject);
        assert_eq!(shape(false, true, None, true, false, false), Shape::NoProject);
        assert_eq!(shape(true, true, None, true, false, false), Shape::Older);
        assert_eq!(shape(true, false, None, true, false, false), Shape::Failed);
        assert_eq!(shape(true, false, None, false, false, false), Shape::Loading);
        assert_eq!(shape(true, false, some, false, false, false), Shape::NoWorkspace);
        assert_eq!(shape(true, false, some, false, true, false), Shape::Opening);
        assert_eq!(shape(true, false, some, false, true, true), Shape::Workspace);
        // An answer that fails once does not take away what is on the page.
        assert_eq!(shape(true, false, some, true, true, true), Shape::Workspace);
        assert_eq!(shape(true, false, some, true, false, false), Shape::NoWorkspace);
    }

    #[test]
    fn a_row_of_the_channel_is_a_block_with_a_number_of_its_own() {
        let rows = vec![
            Row::Day {
                day: 20_816,
                label: "Today".into(),
            },
            Row::Said {
                seq: 1,
                who: "Bat".into(),
                agent: false,
                when: "09:30".into(),
                text: "Morning.".into(),
            },
            Row::Mine {
                seq: 2,
                text: "Morning.".into(),
            },
            Row::Fact {
                seq: 3,
                text: "Bat shared fix/price-rounding · 2 files".into(),
            },
            Row::Said {
                seq: 4,
                who: "Bat's Codex".into(),
                agent: true,
                when: "09:40".into(),
                text: "Done.".into(),
            },
        ];
        let shown = blocks(rows);
        assert!(matches!(&shown[0], Block::Note { id: 20_816, tone: Tone::Dim, text } if text.as_ref() == "Today"));
        assert!(matches!(&shown[1], Block::Said { id: 1, agent: false, who, .. } if who.as_ref() == "Bat"));
        assert!(matches!(&shown[2], Block::User { id: 2, .. }));
        assert!(matches!(&shown[3], Block::Run { id: 3, .. }));
        assert!(matches!(&shown[4], Block::Said { id: 4, agent: true, .. }));
        assert!(blocks(Vec::new()).is_empty());
    }

    #[test]
    fn a_link_that_carries_nothing_says_why() {
        let link = |on, listening, error: Option<&str>| TeamLink {
            on,
            listening,
            error: error.map(str::to_string),
            ..Default::default()
        };
        assert_eq!(link_trouble(&link(true, true, None)), None);
        assert!(
            link_trouble(&link(false, false, None))
                .unwrap()
                .starts_with("The team link is off.")
        );
        assert_eq!(
            link_trouble(&link(true, false, Some("Port 8788 is in use by another program."))).unwrap(),
            "The team link does not listen. Port 8788 is in use by another program."
        );
        assert_eq!(
            link_trouble(&link(true, false, Some(" "))).unwrap(),
            "The team link does not listen yet."
        );
    }

    #[test]
    fn the_line_under_the_message_box_says_who_reads_a_post() {
        // One line whatever the own switch says: that switch is about the agents of this computer.
        assert!(WHO_READS.starts_with("Your teammates read this"));
        assert!(WHO_READS.contains("the agents they let read the channel"));
        assert!(!WHO_READS.contains("agents of this workspace"));
    }

    #[test]
    fn a_request_to_join_says_where_it_stands() {
        let joining = |state: &str, why: Option<&str>| Joining {
            id: "j".into(),
            workspace_name: "cart-demo".into(),
            host: "192.168.1.20:8788".into(),
            state: state.into(),
            why: why.map(str::to_string),
            project_id: None,
        };
        let at = "cart-demo at 192.168.1.20:8788";
        assert_eq!(
            joining_line(&joining("waiting", None)),
            (DotState::Working, format!("{at} · waiting for the admin"))
        );
        assert_eq!(
            joining_line(&joining("refused", None)),
            (DotState::Down, format!("{at} · the admin refused"))
        );
        assert_eq!(
            joining_line(&joining("failed", Some("The code is not the one of this invite."))),
            (
                DotState::Down,
                format!("{at} · The code is not the one of this invite.")
            )
        );
        assert_eq!(
            joining_line(&joining("failed", None)).1,
            format!("{at} · it did not work")
        );
        assert_eq!(joining_line(&joining("joined", None)).0, DotState::Up);
        assert_eq!(joining_line(&joining("later", None)).1, format!("{at} · later"));
        let unnamed = Joining {
            workspace_name: String::new(),
            ..joining("waiting", None)
        };
        assert_eq!(joining_line(&unnamed).1, "192.168.1.20:8788 · waiting for the admin");
    }
}
