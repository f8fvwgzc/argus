//! One chat, with Codex or with Argus's own agent: its header, the conversation, the plan, what Codex
//! asks, and the box under it.
//!
//! The conversation is asked for what is new (`follow.rs`): often while Codex works, now and then
//! while it rests, since a terminal can go on with the same chat. What is written stays in the box
//! until the daemon has it, and waits (`draft.rs`) while another chat is read or no window is open.

use std::path::PathBuf;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, ClipboardItem, Context, Entity, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Task,
    Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState, TextareaState};
use gpui_component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};

use super::data::Taken;
use super::draft::Draft;
use super::follow::{Follow, News};
use super::list::state_word;
use super::model::{ModelButtons, Pick, Picks, access_button};
use super::pictures::{self, Pictures};
use super::question::QuestionCard;
use super::{ChatData, words};
use crate::api::ApiError;
use crate::api::chat::{ChatDetail, ChatModel, PlanStep, Thread};
use crate::state::AppState;
use crate::theme::{self, Palette};
use crate::ui::chat::{Block, ChatView, busy_dots, column};
use crate::ui::projects::data::get;
use crate::ui::projects::sessions::client_icon;
use crate::ui::projects::style;
use crate::ui::transcript::skeleton;
use crate::ui::widgets::{Tone, readable_error, wide_tip};
use crate::ui::{composer, icons, items, parts, reader, widgets};

/// How often a chat is asked for news while Codex works or waits, and while it rests.
const WORKING: Duration = Duration::from_millis(400);
const RESTING: Duration = Duration::from_secs(2);
/// Where the window is low, what Codex asks leaves this much of the conversation.
const LAST_WORDS: Pixels = px(96.);
/// The row over the conversation has an id of its own: those of the daemon count up from 0.
const OLDER_ROW: u64 = u64::MAX;

/// The open chat.
pub struct ChatPage {
    state: Entity<AppState>,
    data: Entity<ChatData>,
    id: Option<SharedString>,
    known: Follow,
    error: Option<SharedString>,
    /// The daemon does not have this chat: it is not asked again.
    gone: bool,
    chat: Entity<ChatView>,
    card: Entity<QuestionCard>,
    input: Entity<TextareaState>,
    pictures: Entity<Pictures>,
    picks: Picks,
    title: Entity<InputState>,
    renaming: bool,
    plan_open: bool,
    /// The changes and refreshes this has asked for news after.
    changes: u64,
    refreshes: u32,
    poll: Option<Task<()>>,
    _subscriptions: Vec<Subscription>,
}

impl ChatPage {
    pub fn new(state: Entity<AppState>, data: Entity<ChatData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = composer::input("Message", window, cx);
        let title = cx.new(|cx| InputState::new(window, cx).placeholder("Name of the chat"));
        let pictures = cx.new(|_| Pictures::new(state.clone()));
        let subscriptions = vec![
            cx.observe_in(&state, window, |this, _, window, cx| this.follow(window, cx)),
            cx.observe_in(&data, window, |this, _, window, cx| this.changed(window, cx)),
            cx.subscribe_in(&data, window, |this, _, taken: &Taken, window, cx| {
                this.taken(taken, window, cx)
            }),
            cx.observe(&pictures, |_, _, cx| cx.notify()),
            // A letter that is still being composed is no change, but it is in the box.
            cx.observe(&input, |_, _, cx| cx.notify()),
            cx.observe_self(Self::keep),
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = event {
                    this.send(cx);
                }
            }),
            cx.subscribe_in(&title, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => {
                    this.rename(cx);
                    this.focus_box(window, cx);
                }
                InputEvent::Blur => this.rename(cx),
                _ => {}
            }),
            // No field loses the focus when the window closes.
            cx.on_release(|this, cx| this.save_name(cx)),
        ];
        let card = cx.new(|cx| QuestionCard::new(data.clone(), window, cx));
        let mut view = Self {
            state,
            data,
            id: None,
            known: Follow::default(),
            error: None,
            gone: false,
            chat: cx.new(ChatView::new),
            card,
            input,
            pictures,
            picks: Picks::default(),
            title,
            renaming: false,
            plan_open: false,
            changes: 0,
            refreshes: 0,
            poll: None,
            _subscriptions: subscriptions,
        };
        view.follow(window, cx);
        view
    }

    /// The chat as the list, the status or the last answer has it: the newest of them.
    fn thread(&self, cx: &App) -> Option<Thread> {
        self.known.chat(self.data.read(cx).chat(self.id.as_ref()?))
    }

    // ---------------------------------------------------------------- news

    fn follow(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let state = self.state.read(cx);
        if !state.shows_chat() {
            self.poll = None;
            return;
        }
        let (id, refreshes) = (state.place.chat.clone(), state.refreshes);
        if id != self.id {
            self.switch(id, window, cx);
        }
        let anew = std::mem::replace(&mut self.refreshes, refreshes) != refreshes;
        if anew || (self.poll.is_none() && !self.gone) {
            self.ask(window, cx);
        }
        cx.notify();
    }

    /// Gives the page to another chat.
    fn switch(&mut self, id: Option<SharedString>, window: &mut Window, cx: &mut Context<Self>) {
        // The name that is being typed is that of the chat before.
        self.save_name(cx);
        self.id = id;
        // Undo must not bring back what was written to the chat before.
        composer::clear(&self.input, window, cx);
        let draft = self.id.as_ref().map(|id| self.data.read(cx).drafts.of(id));
        self.show_draft(draft.unwrap_or_default(), window, cx);
        self.known = Follow::default();
        (self.error, self.gone, self.plan_open) = (None, false, false);
        self.poll = None;
        self.chat.update(cx, |chat, cx| chat.clear(cx));
        self.show_questions(window, cx);
        if self.thread(cx).is_some() {
            self.focus_box(window, cx);
        }
    }

    /// What stands in the box.
    fn draft(&self, cx: &App) -> Draft<Picks> {
        Draft::of(&self.input, &self.pictures, self.picks.clone(), cx)
    }

    fn show_draft(&mut self, draft: Draft<Picks>, window: &mut Window, cx: &mut Context<Self>) {
        self.picks = draft.show(&self.input, &self.pictures, window, cx);
    }

    /// Leaves what stands in the box with the chats, at every change: the window can close any time.
    fn keep(&mut self, cx: &mut Context<Self>) {
        if let Some(id) = self.id.clone() {
            let draft = self.draft(cx);
            self.data.update(cx, |data, _| data.drafts.keep(id, draft));
        }
    }

    fn focus_box(&self, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    /// The daemon took a change, of this chat or another one: what is on its way here is older.
    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let changes = self.data.read(cx).changes();
        if std::mem::replace(&mut self.changes, changes) != changes && self.poll.is_some() {
            self.ask(window, cx);
        }
        cx.notify();
    }

    fn ask(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.id.clone() else { return };
        self.gone = false;
        let client = self.state.read(cx).client();
        self.poll = Some(cx.spawn_in(window, async move |weak, cx| {
            loop {
                let Ok(path) = weak.read_with(cx, |this, _| this.known.path(&id)) else {
                    return;
                };
                let client = client.clone();
                let answer = cx
                    .background_spawn(async move { get::<ChatDetail>(&client, &path) })
                    .await;
                let wait = weak.update_in(cx, |this, window, cx| this.apply(answer, window, cx));
                let Ok(Some(wait)) = wait else { return };
                cx.background_executor().timer(wait).await;
            }
        }));
    }

    /// Takes an answer and says when to ask again.
    fn apply(
        &mut self,
        answer: Result<ChatDetail, ApiError>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Duration> {
        cx.notify();
        let detail = match answer {
            Ok(detail) => detail,
            Err(error) => {
                self.gone = matches!(error, ApiError::Status { status: 404, .. }) || error.is_missing_endpoint();
                self.error = Some(readable_error(&error.to_string()).into());
                if self.gone {
                    self.poll = None;
                }
                return (!self.gone).then_some(RESTING);
            }
        };
        self.error = None;
        let is_first = self.thread(cx).is_none();
        // As the status has it: else the two would replace each other at every answer.
        let listed = Thread {
            compact_limit: None,
            ..detail.thread.clone()
        };
        self.data.update(cx, |data, cx| data.news(&listed, cx));
        let is_active = detail.thread.is_active();
        let news = self.known.take(detail);
        if news != News::Nothing {
            self.show(news, cx);
        } else if self.known.is_moving() {
            self.chat.update(cx, |_, cx| cx.notify());
        }
        self.show_questions(window, cx);
        if is_first {
            self.focus_box(window, cx);
        }
        Some(if is_active { WORKING } else { RESTING })
    }

    /// Hands the rows to the conversation.
    fn show(&mut self, news: News, cx: &mut Context<Self>) {
        let mut blocks = items::blocks(self.known.rows(), |_| None);
        if self.known.older {
            let text = "The beginning of this chat is not shown.".into();
            let (id, tone) = (OLDER_ROW, Tone::Dim);
            blocks.insert(0, Block::Note { id, text, tone });
        }
        let folder = self.thread(cx).map(|chat| chat.cwd).unwrap_or_default();
        self.chat.update(cx, |chat, cx| {
            chat.set_folder(&folder);
            match news {
                // The daemon was started again, or had let go of a chat that nobody looked at.
                News::Anew => chat.set_blocks_anew(blocks, cx),
                _ => chat.set_blocks(blocks, cx),
            }
        });
    }

    fn show_questions(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.id.clone().unwrap_or_default();
        let folder = self.thread(cx).map(|chat| chat.cwd).unwrap_or_default();
        let questions = &self.known.questions;
        let (asked, asks) = (!self.card.read(cx).is_empty(), !questions.is_empty());
        let left = self
            .card
            .update(cx, |card, cx| card.show((&id, &folder), questions, window, cx));
        if asks != asked {
            composer::leave_room(&self.input, asks, cx);
        }
        if left {
            self.focus_box(window, cx);
        }
    }

    // ---------------------------------------------------------------- changes

    fn send(&mut self, cx: &mut Context<Self>) {
        // A line over the box says why another one takes none.
        let Some(chat) = self.thread(cx).filter(Thread::takes_messages) else {
            return;
        };
        let (text, images) = (composer::text(&self.input, cx), self.pictures.read(cx).paths());
        let is_empty = text.is_empty() && images.is_empty();
        if is_empty || (chat.is_own() && !images.is_empty()) {
            return;
        }
        let message = self.picks.message(text, images, &chat);
        self.data.update(cx, |data, cx| data.message(&chat.id, message, cx));
        self.chat.update(cx, |view, cx| view.follow(cx));
    }

    fn taken(&mut self, taken: &Taken, window: &mut Window, cx: &mut Context<Self>) {
        match taken {
            Taken::Message { to: Some(to), message } if self.id.as_ref() == Some(to) => {
                let mut draft = self.draft(cx);
                draft.sent(message);
                self.show_draft(draft, window, cx);
            }
            Taken::Answer { to, question } if self.id.as_ref() == Some(to) => {
                self.known.questions.retain(|q| q.id != *question);
                self.show(News::More, cx);
                self.show_questions(window, cx);
            }
            Taken::Message { .. } | Taken::Answer { .. } => {}
        }
        cx.notify();
    }

    fn start_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(chat) = self.thread(cx) else { return };
        self.renaming = true;
        self.title.update(cx, |title, cx| {
            title.set_value(words::title(&chat), window, cx);
            title.focus(window, cx);
        });
        cx.notify();
    }

    fn rename(&mut self, cx: &mut Context<Self>) {
        self.save_name(cx);
        cx.notify();
    }

    /// Takes the new name when the field is left. An empty one changes nothing.
    fn save_name(&mut self, cx: &mut App) {
        if !std::mem::take(&mut self.renaming) {
            return;
        }
        let name = self.title.read(cx).value().trim().to_string();
        if let Some(chat) = self.thread(cx)
            && !name.is_empty()
            && name != words::title(&chat)
        {
            self.data.update(cx, |data, cx| data.rename(&chat.id, name, cx));
        }
    }

    // ---------------------------------------------------------------- parts

    fn header(&self, chat: &Thread, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let mut lead = vec![
            client_icon(&chat.source).size(px(15.)).flex_none().into_any_element(),
            div().flex_none().child(words::agent(chat.is_own())).into_any_element(),
        ];
        let project = chat.project_id.clone().zip(chat.project.clone());
        if let Some((id, name)) = project {
            lead.push(reader::project_badge(id.into(), name.into(), &self.state, p));
        }
        if let Some(name) = chat.branch.clone().filter(|b| !b.is_empty()) {
            lead.push(reader::branch(name));
        }
        lead.extend(state_word(chat, p));
        let title = if self.renaming {
            // The component's own line is too low for a title: it cuts the lower part of y and g.
            div()
                .flex_1()
                .min_w_0()
                .border_b_1()
                .border_color(p.line_strong)
                .font_weight(gpui::FontWeight::SEMIBOLD)
                .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, window, cx| {
                    if event.keystroke.key == "escape" {
                        this.renaming = false;
                        this.focus_box(window, cx);
                        cx.notify();
                    }
                }))
                .child(
                    Input::new(&self.title)
                        .appearance(false)
                        .px_0()
                        .line_height(px(28.))
                        .text_size(theme::TITLE),
                )
                .into_any_element()
        } else {
            parts::reader_title(words::title(chat))
        };
        parts::ReaderHeader {
            id: "chat-header",
            lead,
            actions: vec![self.menu(chat, cx)],
            title,
            meta: self.facts(chat, p, cx),
        }
        .build(p)
        .into_any_element()
    }

    fn menu(&self, chat: &Thread, cx: &Context<Self>) -> AnyElement {
        let (view, data, chat) = (cx.entity(), self.data.clone(), chat.clone());
        parts::icon_button("chat-menu", icons::more(), "More")
            .dropdown_menu(move |menu, _, _| {
                let act = |label: &'static str, act: fn(&mut ChatData, &str, &mut Context<ChatData>)| {
                    let (data, id) = (data.clone(), chat.id.clone());
                    PopupMenuItem::new(label).on_click(move |_, _, cx| data.update(cx, |data, cx| act(data, &id, cx)))
                };
                let copy = |label: &'static str, text: String| {
                    PopupMenuItem::new(label)
                        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone())))
                };
                let view = view.clone();
                // The rest needs a chat that this Codex can take up. How a terminal goes on with it
                // helps also where another Codex has it: its window may be closed.
                let rests = !chat.is_active() && !chat.is_elsewhere();
                let free = rests && !chat.archived;
                let to_terminal = match chat.is_elsewhere() {
                    true => act("Continue in Terminal", ChatData::copy_resume).disabled(chat.archived),
                    false => act("Continue in Terminal", ChatData::to_terminal).disabled(!free),
                };
                let mut menu = menu.item(
                    PopupMenuItem::new("Rename")
                        .disabled(chat.archived)
                        .on_click(move |_, window, cx| view.update(cx, |this, cx| this.start_rename(window, cx))),
                );
                if !chat.cwd.is_empty() {
                    let folder = PathBuf::from(&chat.cwd);
                    menu = menu
                        .item(PopupMenuItem::new("Show in Finder").on_click(move |_, _, cx| cx.reveal_path(&folder)))
                        .item(copy("Copy path", chat.cwd.clone()));
                }
                let archive = if chat.archived {
                    act("Take out of the archive", |data, id, cx| data.archive(id, false, cx))
                } else {
                    act("Archive", |data, id, cx| data.archive(id, true, cx))
                };
                let menu = menu.item(copy("Copy chat id", chat.id.clone())).separator();
                // A copy and a terminal are Codex's.
                let menu = match chat.is_own() {
                    true => menu,
                    false => menu.item(act("Go on in a copy", ChatData::fork)).item(to_terminal),
                };
                menu.item(act("Compact now", ChatData::compact).disabled(!free))
                    .separator()
                    .item(archive.disabled(!rests))
            })
            .into_any_element()
    }

    /// The lines under the title: the model and its tokens, the folder, and what Argus did.
    fn facts(&self, chat: &Thread, p: &Palette, cx: &Context<Self>) -> Vec<AnyElement> {
        let state = self.state.read(cx);
        let status = self.data.read(cx).status.clone();
        let models = status.as_ref().map(|s| s.models.as_slice()).unwrap_or_default();
        let model = words::model_name(models, &chat.model, &chat.effort);
        let tokens = chat.tokens.as_ref();
        let facts = tokens.map(|t| reader::token_facts(&words::token_use(t)).join(" · "));
        let fill = tokens.and_then(|t| match chat.is_own() {
            true => words::own_fill(t),
            false => words::fill(t, words::compacts_at(state.status_json.as_deref(), chat)),
        });
        let mut lines = Vec::new();
        if !model.is_empty() || facts.is_some() {
            lines.push(
                h_flex()
                    .min_w_0()
                    .gap(theme::SM)
                    .children((!model.is_empty()).then(|| reader::model_badge(model, p)))
                    .children(facts.map(|facts| reader::line("chat-tokens", facts)))
                    .children(fill.map(|fill| {
                        div()
                            .id("chat-fill")
                            .flex_none()
                            .child(reader::fill_bar(fill.share, fill.of, p))
                            .tooltip(wide_tip(fill.text))
                    }))
                    .into_any_element(),
            );
        }
        if !chat.cwd.is_empty() {
            let changed = words::changed_files(&self.known.items);
            lines.push(
                h_flex()
                    .min_w_0()
                    .gap(theme::SM)
                    .child(reader::fact(
                        "chat-folder",
                        icons::dense::folder(),
                        style::tilde(&chat.cwd),
                    ))
                    .children(
                        chat.project_id
                            .clone()
                            .filter(|_| changed > 0)
                            .map(|project| self.changes(project, chat.cwd.clone(), changed, p)),
                    )
                    .into_any_element(),
            );
        }
        let row = state.status.as_ref().and_then(|s| {
            s.sessions
                .iter()
                .find(|row| row.id == chat.id)
                .and_then(words::argus_did)
        });
        lines.extend(row.map(|did| reader::fact("chat-argus", icons::dense::scissors(), did)));
        // A question needs the room more.
        let status = status.iter().filter(|_| !chat.is_waiting() && !chat.is_own());
        lines.extend(status.flat_map(|status| obstacles(status, p)));
        lines
    }

    /// "3 files changed", which opens them.
    fn changes(&self, project: String, folder: String, count: usize, p: &Palette) -> AnyElement {
        let (state, ink) = (self.state.clone(), p.ink);
        let words = format!("{} changed", widgets::counted(count as i64, "file"));
        div()
            .id("chat-changes")
            .flex_none()
            .cursor_pointer()
            .hover(move |s| s.text_color(ink))
            .child(parts::meta_item(icons::dense::file_diff(), words))
            .tooltip(wide_tip("Show the changes of this folder"))
            .on_click(move |_, _, cx| {
                state.update(cx, |s, cx| s.show_changes(project.clone(), Some(folder.clone()), cx))
            })
            .into_any_element()
    }

    /// What Codex does now, or why it does not go on.
    fn status(&self, chat: &Thread, p: &Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let data = self.data.read(cx);
        let row = || h_flex().w_full().pb(theme::SM).gap(theme::SM).text_size(theme::LABEL);
        let codex = data.status.as_ref().filter(|_| !chat.is_own());
        let codex = codex.map(|s| s.codex.error.replace('`', ""));
        let trouble = self
            .error
            .as_ref()
            .map(SharedString::to_string)
            .or(codex.filter(|e| !e.is_empty()))
            .or_else(|| {
                let failed = chat.error.as_ref().filter(|e| !e.is_empty());
                failed
                    .filter(|_| !chat.is_active() && !self.known.ends_with_error())
                    .map(|e| readable_error(e))
            });
        let (id, copied) = (chat.id.clone(), self.data.clone());
        let row = if let Some(why) = trouble {
            row().text_color(p.bad).child(div().min_w_0().child(why))
        } else if chat.is_elsewhere() {
            row()
                .text_color(p.dim)
                .child(div().min_w_0().flex_1().child(words::ELSEWHERE))
                .child(small("chat-copy", "Go on in a copy", data.is_sending(&id), move |cx| {
                    copied.update(cx, |data, cx| data.fork(&id, cx))
                }))
        } else if chat.archived {
            row()
                .text_color(p.dim)
                .child(div().min_w_0().flex_1().child("This chat is in the archive."))
                .child(small(
                    "chat-unarchive",
                    "Take it out",
                    data.is_sending(&id),
                    move |cx| copied.update(cx, |data, cx| data.archive(&id, false, cx)),
                ))
        } else if let Some((line, whole)) = words::goes_on(&self.known.commands()) {
            row()
                .text_color(p.dim)
                .child(reader::line_for("chat-goes-on", line, whole).flex_1())
                .child(small("chat-end-commands", "Stop", data.is_sending(&id), move |cx| {
                    copied.update(cx, |data, cx| data.stop(&id, cx))
                }))
        } else if chat.is_running() {
            let since = self.known.turn_began();
            let time = since.map(|at| widgets::unix_now_ms() - at).filter(|ms| *ms >= 1000);
            row()
                .text_color(p.dim)
                .child(busy_dots("chat-busy", p))
                .child(words::busy(chat.is_own(), self.known.has_no_words()))
                .children(time.map(|ms| {
                    div()
                        .flex_none()
                        .font_features(theme::tabular())
                        .child(style::duration(ms))
                }))
        } else {
            return None;
        };
        Some(column(row).into_any_element())
    }

    /// Codex's plan while it is not done, folded to its current step.
    fn plan(&self, chat: &Thread, p: &Palette, cx: &Context<Self>) -> Option<AnyElement> {
        let plan = &self.known.plan;
        let summary = words::plan(plan)
            .filter(|(done, _)| chat.is_active() || *done < plan.len())?
            .1;
        let open = self.plan_open;
        let head = parts::fold_head("chat-plan", "Plan", summary, open, p).on_click(cx.listener(|this, _, _, cx| {
            this.plan_open = !this.plan_open;
            cx.notify();
        }));
        let card = parts::fold_card(p).child(head).when(open, |s| {
            s.child(
                v_flex()
                    .id("chat-plan-steps")
                    .max_h(px(180.))
                    .overflow_y_scroll()
                    .px(theme::MD)
                    .pb(theme::SM)
                    .gap(theme::XS)
                    .children(plan.iter().map(|step| plan_step(step, p))),
            )
        });
        Some(column(div().pb(theme::SM).child(card)).into_any_element())
    }

    fn message_box(&self, chat: &Thread, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let data = self.data.read(cx);
        let own = chat.is_own();
        // A chat stays with the agent it began with, and with its model when that is none of these.
        let models = data.status.iter().flat_map(|s| &s.models);
        let models: Vec<ChatModel> = models
            .filter(|m| m.is_own() == own || m.id == chat.model)
            .cloned()
            .collect();
        let full = data.status.as_ref().is_some_and(|s| s.defaults.full_access);
        let (active, sending) = (chat.is_active(), data.is_sending(&chat.id));
        let access = self.picks.access.as_deref().unwrap_or(&chat.access);
        let note = if chat.is_waiting() {
            "Read after your answer."
        } else if active && own {
            "Argus agent is at work. Stop it, or wait until it is done."
        } else if active {
            "Codex is at work: a message goes into this turn."
        } else if own && !self.pictures.read(cx).is_empty() {
            pictures::NOT_OWN
        } else if self.picks.is_other_model(chat) && own {
            "The other model begins with a short form of this chat."
        } else if self.picks.is_other_model(chat) {
            "Codex then reads this chat again once, without the cache."
        } else {
            words::access_text(words::access_of(own, access), full)
        };
        let pick = self.picks.model.clone().unwrap_or_else(|| Pick::of(chat));
        let (to_access, to_model) = (cx.entity(), cx.entity());
        let access = access_button(own, access, full, active, p, move |access, cx| {
            to_access.update(cx, |this, cx| {
                this.picks.access = Some(access.to_string());
                cx.notify();
            })
        });
        let model = ModelButtons {
            id: "chat-model",
            models: &models,
            chosen: Some(&pick),
            as_set: None,
            disabled: active,
            no_codex: None,
        };
        let model = model.build(p, move |pick, cx| {
            to_model.update(cx, |this, cx| {
                this.picks.model = pick;
                cx.notify();
            })
        });
        // None of it can be changed now, and the question needs the room.
        let left = match chat.is_waiting() {
            true => Vec::new(),
            false => std::iter::once(access).chain(model).collect(),
        };
        let (has_words, has_pictures) = (
            !composer::text(&self.input, cx).is_empty(),
            !self.pictures.read(cx).is_empty(),
        );
        let empty = if own {
            !has_words || has_pictures
        } else {
            !has_words && !has_pictures
        };
        let send = Button::new("chat-send")
            .label("Send")
            .primary()
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .loading(sending)
            .disabled(empty || sending || !chat.takes_messages())
            .on_click(cx.listener(|this, _, _, cx| this.send(cx)));
        let stop = active.then(|| {
            let (data, id) = (self.data.clone(), chat.id.clone());
            composer::stop_button("chat-stop", move |cx| data.update(cx, |data, cx| data.stop(&id, cx)))
                .into_any_element()
        });
        let pictures = (!own).then(|| pictures::button("chat-pictures", &self.pictures));
        let actions = pictures.into_iter().chain(stop).chain([send.into_any_element()]);
        composer::composer_with(
            &self.input,
            pictures::extras(&self.pictures, &self.input, p, cx),
            Some(note.into()),
            left,
            actions.collect(),
            p,
        )
    }

    /// The conversation, or what stands in its place.
    fn body(&self, p: &Palette, cx: &Context<Self>) -> AnyElement {
        if !self.known.is_loaded() {
            // Why not stands over the message box.
            return if self.error.is_some() {
                div().into_any_element()
            } else {
                skeleton()
            };
        }
        if self.chat.read(cx).is_empty() {
            return parts::empty_card(icons::message(), "Nothing was said yet", "", None, p);
        }
        self.chat.clone().into_any_element()
    }
}

/// Quiet lines about what keeps Argus from helping, each with what to do about it.
pub fn obstacles(status: &crate::api::chat::ChatStatus, p: &Palette) -> Vec<AnyElement> {
    let lines = words::obstacles(status).into_iter();
    lines
        .map(|text| {
            h_flex()
                .min_w_0()
                .items_start()
                .gap(theme::XS)
                .child(
                    h_flex()
                        .flex_none()
                        .h(theme::LABEL * 1.5)
                        .child(icons::dense::alert().size(px(12.)).text_color(p.warn)),
                )
                .child(div().min_w_0().line_height(gpui::relative(1.5)).child(text))
                .into_any_element()
        })
        .collect()
}

/// A small button at the end of a line.
fn small(id: &'static str, label: &'static str, busy: bool, act: impl Fn(&mut App) + 'static) -> Button {
    Button::new(id)
        .label(label)
        .small()
        .flex_none()
        .rounded(theme::RADIUS_BUTTON)
        .loading(busy)
        .disabled(busy)
        .on_click(move |_, _, cx| act(cx))
}

fn plan_step(step: &PlanStep, p: &Palette) -> AnyElement {
    let (mark, color) = match step.status.as_str() {
        "done" => (
            icons::dense::check().size(px(12.)).text_color(p.dim).into_any_element(),
            p.dim,
        ),
        "running" => (
            div().size(style::DOT).rounded_full().bg(p.accent).into_any_element(),
            p.ink,
        ),
        _ => (
            div()
                .size(style::DOT)
                .rounded_full()
                .border_1()
                .border_color(p.dim)
                .into_any_element(),
            p.dim,
        ),
    };
    h_flex()
        .w_full()
        .items_start()
        .gap(theme::SM)
        .text_size(theme::CAPTION)
        .line_height(px(18.))
        .text_color(color)
        .child(h_flex().flex_none().w(px(14.)).h(px(18.)).justify_center().child(mark))
        .child(div().flex_1().min_w_0().child(step.step.clone()))
        .into_any_element()
}

impl Render for ChatPage {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let Some(chat) = self.thread(cx) else {
            return match self.error.clone() {
                Some(error) => {
                    let again = small("chat-again", "Try again", false, {
                        let state = self.state.clone();
                        move |cx| state.update(cx, |s, cx| s.refresh(cx))
                    });
                    let again = Some(again.into_any_element());
                    parts::empty_card(icons::message(), "The chat did not load", error, again, &p)
                }
                None => div().size_full().bg(p.surface).child(skeleton()).into_any_element(),
            };
        };
        let asks = !self.card.read(cx).is_empty();
        v_flex()
            .size_full()
            .bg(p.surface)
            .child(self.header(&chat, &p, cx))
            .child(div().flex_1().flex_basis(LAST_WORDS).min_h_0().child(self.body(&p, cx)))
            .children(self.status(&chat, &p, cx))
            .children(self.plan(&chat, &p, cx).filter(|_| !asks))
            .children(asks.then(|| self.card.clone()))
            .child(self.message_box(&chat, &p, cx))
            .into_any_element()
    }
}
