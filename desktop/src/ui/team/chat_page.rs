//! Workspaces > Chat: the channel of the workspace, the agents that were asked, what the own
//! agents want to post, and the message box; in a wide window the panel (`panel.rs`) at the
//! right.
//!
//! The channel is a conversation (`ui/chat.rs`): what others said is at the left under their
//! name, what was said here at the right, what Argus wrote down is a slim line, and a pill
//! names the day where it changes (`channel.rs`). The chat follows its foot only while the
//! reader is there.
//!
//! The line in the message box says what happens when the text is sent (`message_line.rs`), and
//! its two menus write names into it (`ask_menus.rs`). There is one box, and a text for each
//! workspace: what was written to one waits while
//! another one shows ([`Drafts`]), and a message the engine did not take goes back to the
//! workspace it was for.

use std::collections::BTreeSet;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, Context, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, div,
    px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{InputEvent, TextareaState};
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};

use super::agent_words::{self, Act, Status};
use super::branches::words as branch_words;
use super::data::{STOP, TeamData};
use super::dialogs::Ask;
use super::ready_card::ReadyCard;
use super::{ask_menus, calls, channel, core_cards, message_line, page, panel, words};
use crate::api::team::{Draft, Workspace};
use crate::api::workspace::Of;
use crate::state::{AppState, WorkspacePart};
use crate::theme::{self, Palette};
use crate::ui::chat::{ChatView, Go, column};
use crate::ui::composer::{Drafts, Unsent, is_own_click};
use crate::ui::transcript::skeleton;
use crate::ui::widgets::{Tone, local_day_number, local_time, state_dot, unix_now};
use crate::ui::{composer, icons};

/// The chat of the workspace that is shown.
pub struct ChatPage {
    state: Entity<AppState>,
    data: Entity<TeamData>,
    chat: Entity<ChatView>,
    card: Entity<ReadyCard>,
    message: Entity<TextareaState>,
    /// The workspace the text in the box is for.
    of: Option<SharedString>,
    /// What was written to other workspaces and not sent.
    drafts: Drafts,
    /// The workspaces a message is on its way to.
    sending: BTreeSet<SharedString>,
    /// What the channel shows: of which workspace, which version of its posts, on which day, and
    /// what of the workspace its rows name.
    shown: (Option<SharedString>, u64, i64, Vec<(String, String)>),
    _subscriptions: Vec<Subscription>,
}

impl ChatPage {
    pub fn new(state: Entity<AppState>, data: Entity<TeamData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let chat = cx.new(ChatView::new);
        let card = cx.new(|cx| ReadyCard::new(data.clone(), cx));
        let message = composer::input("Message to the team", window, cx);
        let reader = chat.downgrade();
        data.update(cx, |data, _| {
            data.set_reader(move |cx| reader.upgrade().is_some_and(|chat| chat.read(cx).follows_end()));
        });
        let (app, team) = (state.downgrade(), data.downgrade());
        chat.update(cx, |chat, _| {
            chat.set_way(move |go, _, cx| {
                if let (Some(app), Some(team)) = (app.upgrade(), team.upgrade()) {
                    follow_link(go, &app, &team, cx);
                }
            });
        });
        let subscriptions = vec![
            cx.observe_in(&state, window, |this, _, window, cx| this.follow(window, cx)),
            cx.observe_in(&data, window, |this, _, window, cx| this.follow(window, cx)),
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
            card,
            message,
            of: None,
            drafts: Drafts::default(),
            sending: BTreeSet::new(),
            shown: (None, 0, 0, Vec::new()),
            _subscriptions: subscriptions,
        };
        view.follow(window, cx);
        view
    }

    /// The workspace that is shown, once its members are here.
    fn workspace(&self, cx: &App) -> Option<Arc<Workspace>> {
        self.data.read(cx).shown_workspace(cx)
    }

    /// Gives the box to the workspace that shows now, and hands its channel to the chat when it
    /// changed.
    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self
            .data
            .read(cx)
            .shown_row(cx)
            .map(|row| SharedString::from(row.id.clone()));
        // On a page without a workspace the text stays where it was written.
        if id.is_some() && id != self.of {
            let before = std::mem::replace(&mut self.of, id);
            self.drafts
                .switch(&self.message, (before, self.of.as_ref()), window, cx);
        }
        self.take_text(window, cx);
        self.show(cx);
    }

    /// Puts what another page wrote for this workspace (the name of an agent, of a branch) in
    /// front of what stands in the box. The person goes on from there: nothing is sent.
    fn take_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.of.clone() else { return };
        let Some(text) = self.data.update(cx, |data, _| data.take_text(&id)) else {
            return;
        };
        self.write(&text, window, cx);
    }

    /// Puts `text` in front of what stands in the box, once.
    fn write(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let written = self.message.read(cx).value().to_string();
        composer::put(&self.message, in_front(text, &written), window, cx);
        self.message.update(cx, |input, cx| input.focus(window, cx));
    }

    fn show(&mut self, cx: &mut Context<Self>) {
        let now = unix_now();
        let data = self.data.read(cx);
        let held = self.of.as_ref().and_then(|id| data.held(id));
        let version = held.map_or(0, |held| held.version);
        let workspace = held.and_then(|held| held.workspace.clone()).unwrap_or_default();
        let day = local_day_number(now).unwrap_or(0);
        let wanted = (self.of.clone(), version, day, named_in_rows(&workspace));
        if wanted != self.shown {
            let another = wanted.0 != self.shown.0;
            let blocks = held.map_or_else(Vec::new, |held| {
                channel::blocks(&held.posts, &workspace, now, &|at| local_time(at as f64))
            });
            self.shown = wanted;
            self.chat.update(cx, |chat, cx| {
                if another {
                    chat.clear(cx);
                }
                chat.set_blocks(blocks, cx);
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
        let to = SharedString::from(workspace.id.clone());
        let too_long = text.chars().count() > message_line::MOST;
        if text.is_empty() || too_long || !self.sending.insert(to.clone()) {
            return;
        }
        composer::clear(&self.message, window, cx);
        self.chat.update(cx, |chat, cx| chat.follow(cx));
        let (id, words) = (to.clone(), text.clone());
        let task = self
            .state
            .read(cx)
            .call(cx, move |client| calls::say(client, &id, &words));
        cx.spawn_in(window, async move |this, cx| {
            let answer = task.await;
            this.update_in(cx, |this, window, cx| {
                this.sending.remove(&to);
                match answer {
                    Ok(answer) => this.data.update(cx, |data, cx| data.sent(&to, answer.post, cx)),
                    Err(error) => {
                        this.give_back(to, text, window, cx);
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

    /// A message that was not sent goes back to where it was written: into the box, before what
    /// was written since, or to the text that waits for its workspace.
    fn give_back(&mut self, to: SharedString, text: String, window: &mut Window, cx: &mut Context<Self>) {
        match self.of.as_ref() == Some(&to) {
            true => Unsent { to: Some(to), text }.give_back(&self.message, window, cx),
            false => self.drafts.keep(to, &text),
        }
    }

    // ---------------------------------------------------------------- the drafts of the agents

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

    // ---------------------------------------------------------------- the message box

    /// The message box, or why there is none.
    fn composer(&self, workspace: &Arc<Workspace>, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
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
        let sending = self.sending.contains(workspace.id.as_str());
        let text = composer::text(&self.message, cx);
        let line = message_line::line(&text, workspace, unix_now(), &|at| local_time(at as f64));
        let send = Button::new("team-send")
            .label("Send")
            .primary()
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .loading(sending)
            .disabled(sending || line.stops || text.is_empty())
            .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)));
        let menus = vec![
            ask_menus::agents(&self.data, &self.message, workspace, p),
            ask_menus::branches(&self.data, &self.message, workspace, p),
        ];
        let line = self.line(workspace, line, p);
        composer::composer_saying(&self.message, Some(line), menus, vec![send.into_any_element()], p)
    }

    /// What happens when the text is sent.
    fn line(&self, workspace: &Workspace, line: message_line::Line, p: &Palette) -> AnyElement {
        let colour = match (line.stops, line.warns) {
            (true, _) => p.bad,
            (_, true) => p.warn,
            _ => p.dim,
        };
        let new = line.new_branch.map(|name| {
            let ask = Ask::NewBranch {
                workspace: workspace.id.clone(),
                name: Some(name),
            };
            div()
                .id("team-line-new-branch")
                .flex_none()
                .cursor_pointer()
                .text_color(p.accent)
                .hover(|s| s.underline())
                .child("New branch…")
                .on_click(page::asks(&self.data, ask))
        });
        h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .gap(theme::SM)
            .child(div().min_w_0().text_color(colour).child(line.text))
            .children(new)
            .into_any_element()
    }

    // ---------------------------------------------------------------- the agents that were asked

    /// One line for an agent that works, or that was asked and has not answered.
    fn status(&self, at: usize, row: Status, workspace: &Workspace, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let button = |label: &'static str| {
            Button::new(("team-status-act", at))
                .label(label)
                .ghost()
                .small()
                .flex_none()
                .rounded(theme::RADIUS_BUTTON)
        };
        let act = row.act.map(|act| match act {
            Act::Stop => {
                let (data, id) = (self.data.clone(), workspace.id.clone());
                button("Stop")
                    .loading(self.data.read(cx).is_busy(STOP))
                    .on_click(move |event, _, cx| {
                        if is_own_click(event) {
                            data.update(cx, |data, cx| data.stop_agent(&id, cx));
                        }
                    })
            }
            Act::TurnOn => button("Turn it on…").on_click(page::asks(
                &self.data,
                Ask::MyAgent {
                    workspace: workspace.id.clone(),
                },
            )),
            Act::GoOn(handle) => button("Write to it").on_click(cx.listener(move |this, _, window, cx| {
                this.write(&format!("@{handle} "), window, cx);
            })),
        });
        h_flex()
            .w_full()
            .min_w_0()
            .min_h(px(28.))
            .gap(theme::SM)
            .px(theme::XS)
            .text_size(theme::CAPTION)
            .text_color(p.dim)
            .font_features(theme::tabular())
            .child(state_dot(("team-status", at), row.dot, p))
            .child(div().min_w_0().child(row.text))
            .children(act)
            .into_any_element()
    }

    fn channel(&self, workspace: &Arc<Workspace>, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let data = self.data.read(cx);
        let held = data.held(&workspace.id);
        let error = held.and_then(|held| held.error.clone());
        let alone = workspace.members.iter().filter(|member| !member.left).count() <= 1;
        let body = if !held.is_some_and(|held| held.loaded) {
            match error {
                Some(error) => page::sentence("The channel did not load", error, None, p),
                None => skeleton(),
            }
        } else if self.chat.read(cx).is_empty() && alone {
            let invite = data
                .row(&workspace.id)
                .and_then(|row| page::invite_button("team-invite-alone", &self.data, row, true));
            page::sentence(
                "Only you are here yet",
                "Invite your team, or ask your own agent something.".into(),
                invite,
                p,
            )
        } else if self.chat.read(cx).is_empty() {
            page::sentence(
                "Nothing was said yet",
                "Write to the team, or ask an agent with the button below.".into(),
                None,
                p,
            )
        } else {
            self.chat.clone().into_any_element()
        };
        let posts = held.map(|held| held.posts.as_slice()).unwrap_or_default();
        let asked = agent_words::statuses(workspace, posts, unix_now(), &|at| local_time(at as f64));
        let asked: Vec<AnyElement> = asked
            .into_iter()
            .enumerate()
            .map(|(at, row)| self.status(at, row, workspace, p, cx))
            .collect();
        let drafts: Vec<AnyElement> = workspace
            .drafts
            .iter()
            .map(|draft| self.draft(workspace, draft, p, cx))
            .collect();
        // Somebody at another computer waits for the answer: what is left to do on this one comes
        // after it. Both together would leave a low window no room for the posts.
        let cards = core_cards::cards(&self.data, Some(&workspace.id), p, cx);
        let over = match cards.is_empty() {
            true => self.card.clone().into_any_element(),
            // The posts scroll away at a line under the cards, clear of their edge.
            false => div()
                .w_full()
                .flex_none()
                .pb(theme::MD)
                .border_b_1()
                .border_color(p.hairline)
                .child(column(v_flex().w_full().pt(theme::LG).gap(theme::SM).children(cards)))
                .into_any_element(),
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(over)
            .child(div().flex_1().min_h_0().child(body))
            .when(!asked.is_empty(), |s| {
                s.child(column(v_flex().w_full().mb(theme::SM).children(asked)))
            })
            .when(!drafts.is_empty(), |s| {
                s.child(column(v_flex().w_full().children(drafts)))
            })
            .child(self.composer(workspace, p, cx))
            .into_any_element()
    }
}

/// A text of another page in front of what was written; not twice.
fn in_front(text: &str, written: &str) -> String {
    match written.trim_start().starts_with(text.trim_end()) && !text.trim().is_empty() {
        true => written.to_string(),
        false => format!("{text}{written}"),
    }
}

/// What of a workspace the rows of its channel name: its repositories and branches. When one of
/// them comes or gets another name, the rows are made anew.
fn named_in_rows(workspace: &Workspace) -> Vec<(String, String)> {
    let repos = workspace.repos.iter().map(|repo| (repo.id.clone(), repo.name.clone()));
    let branches = workspace.branches.iter().map(|branch| {
        let pulls = branch.repos.iter().filter_map(|repo| repo.pull.as_ref());
        (
            branch.id.clone(),
            pulls
                .filter_map(|pull| pull.url.as_deref())
                .collect::<Vec<_>>()
                .join(" "),
        )
    });
    repos.chain(branches).collect()
}

/// Where something in a post leads.
fn follow_link(go: Go, state: &Entity<AppState>, data: &Entity<TeamData>, cx: &mut App) {
    let Some(id) = data.read(cx).shown_row(cx).map(|row| row.id.clone()) else {
        return;
    };
    match go {
        Go::Branch(branch) => state.update(cx, |state, cx| state.open_branch(&id, &branch, Of::Together, cx)),
        Go::Changes { branch, member, agent } => {
            let of = data.read(cx).workspace(&id).and_then(|workspace| {
                let known = workspace.branch(&branch)?;
                Some(branch_words::changed_by(workspace, known, &member, agent))
            });
            let of = of.unwrap_or_default();
            state.update(cx, |state, cx| state.open_branch(&id, &branch, of, cx));
        }
        Go::People => state.update(cx, |state, cx| state.open_workspace(id, WorkspacePart::People, cx)),
        Go::Web(address) => cx.open_url(&address),
        // The chat goes there by itself.
        Go::Post(_) => {}
    }
}

impl Render for ChatPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(workspace) = self.workspace(cx) else {
            return div().size_full();
        };
        // The panel says in short what the other pages show. In a narrow window it would leave
        // the channel no room, and the pages are one click away.
        let panel = (!self.state.read(cx).is_narrow()).then(|| {
            let listening = self.data.read(cx).listening();
            panel::panel(&workspace, listening, &self.data, unix_now(), &p, cx)
        });
        h_flex()
            .size_full()
            .items_start()
            .child(self.channel(&workspace, &p, cx))
            .children(panel)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_of_another_page_stands_in_front_of_what_was_written_once() {
        assert_eq!(in_front("@saraa-agent ", ""), "@saraa-agent ");
        assert_eq!(in_front("#fix-login ", "look at this"), "#fix-login look at this");
        // Asked twice from People: the name is there already.
        assert_eq!(in_front("@saraa-agent ", "@saraa-agent look"), "@saraa-agent look");
    }

    #[test]
    fn the_rows_are_made_anew_when_what_they_name_changes() {
        use crate::api::workspace::Repo;
        let mut shop = Workspace::default();
        let before = named_in_rows(&shop);
        shop.repos.push(Repo {
            id: "r_1".into(),
            name: "web".into(),
            ..Default::default()
        });
        assert_ne!(before, named_in_rows(&shop));
    }
}
