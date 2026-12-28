//! What Codex asks, as a card over the message box: the command or the change it is about, and the
//! answers as buttons. The turn stands still until one is clicked.
//!
//! Nothing is answered by accident. The card never takes the focus by itself; a digit answers only
//! while the card itself has it, and Return sends only what was typed in a field of the card; nothing
//! counts in the first moment after a question came, when a click was still meant for what was there
//! before.
//!
//! Whoever says yes knows whether there is more to read: as long as a part of it is out of sight, a line
//! over the answers says how much, and the digit of a yes shows it instead of answering.
//!
//! Commands, changes and what is typed here are never logged.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, AppContext as _, Bounds, ClickEvent, ClipboardItem, Context, Div, Entity, FocusHandle, FontWeight,
    InteractiveElement as _, IntoElement, KeyDownEvent, ParentElement as _, Pixels, Render, Role, ScrollHandle,
    SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window, canvas, div, point, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::input::{Input, InputEvent, InputState};
use gpui_component::radio::{Radio, RadioGroup};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::{Disableable as _, Sizable as _, h_flex, v_flex};

use super::ChatData;
use super::data::Answer;
use crate::api::chat::{Choice, Field, Question, Thread};
use crate::api::reviewer::ChangedFile;
use crate::theme::{self, Palette};
use crate::ui::chat::{code, column, diff};
use crate::ui::overlay::ButtonHeights as _;
use crate::ui::projects::style;
use crate::ui::{composer, icons, widgets};

/// How long a new question takes no answer.
const SETTLE: Duration = Duration::from_millis(400);
/// Longest question over the card. All of a longer one is in the card, which scrolls.
const TITLE: usize = 140;
/// The answer the button under the fields stands for.
const ACCEPT: &str = "accept";
/// The line that says how much is below.
const MORE: Pixels = px(24.);
/// The circle of an option with the room beside it. The text of an option is as wide as the option without
/// it, so the end of the option leaves the same room.
const CIRCLE: Pixels = px(20.);
/// The least the body moves on, about a line.
const STEP: Pixels = px(18.);
/// What a yes for always means: the button says for what.
const ALWAYS: &str = "Counts in every chat from then on, without a question and without the sandbox.";

/// What is chosen in a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Chosen {
    Option(usize),
    /// What is typed.
    Other,
}

impl Chosen {
    /// What stands at this place of the list: "Something else" comes after the options.
    fn at(place: usize, options: usize) -> Self {
        if place < options {
            Self::Option(place)
        } else {
            Self::Other
        }
    }

    fn place(self, options: usize) -> usize {
        match self {
            Self::Option(ix) => ix,
            Self::Other => options,
        }
    }
}

/// What is picked and typed for a question and not sent, by field. It may be a password, so there is no way
/// to print it.
#[derive(Clone, Default, PartialEq)]
struct Filled {
    chosen: HashMap<String, Chosen>,
    typed: HashMap<String, String>,
}

/// The answers that were begun. The card shows one chat and goes with the window, so [`ChatData`] has them.
/// Every chat asks one thing after the other: there is at most one of it.
#[derive(Default)]
pub struct Begun(HashMap<SharedString, (Asked, Filled)>);

/// The id of a question and when it came: the daemon counts anew when it starts.
type Asked = (String, i64);

/// What the parts of the body are counted in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Unit {
    Line,
    Option,
    Question,
}

/// A part of the body, where the last frame drew it.
#[derive(Debug, Clone, Copy)]
struct Part {
    unit: Unit,
    place: Bounds<Pixels>,
    /// The height of one of its units.
    each: Pixels,
}

type Drawn = Rc<RefCell<Vec<Part>>>;

/// The first open question of a chat.
pub struct QuestionCard {
    data: Entity<ChatData>,
    chat: SharedString,
    /// The chat's folder. A command that runs there does not say so.
    folder: String,
    questions: Vec<Question>,
    /// When the first one came, or a key showed more of it.
    since: Instant,
    focus: FocusHandle,
    /// Has the focus after the line about the rest is gone. It stands in its place, so that Tab goes on to the
    /// buttons and not to the first field again.
    end: FocusHandle,
    scroll: ScrollHandle,
    drawn: Drawn,
    chosen: HashMap<String, Chosen>,
    typed: HashMap<String, Entity<InputState>>,
    typing: Vec<Subscription>,
    _subscriptions: Vec<Subscription>,
}

impl QuestionCard {
    pub fn new(data: Entity<ChatData>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let (focus, end) = (cx.focus_handle(), cx.focus_handle());
        let subscriptions = vec![
            cx.observe(&data, |_, _, cx| cx.notify()),
            cx.on_focus(&focus, window, |_, _, cx| cx.notify()),
            cx.on_blur(&focus, window, |_, _, cx| cx.notify()),
            cx.on_focus(&end, window, |_, _, cx| cx.notify()),
            cx.on_blur(&end, window, |_, _, cx| cx.notify()),
        ];
        Self {
            data,
            chat: SharedString::default(),
            folder: String::new(),
            questions: Vec::new(),
            since: Instant::now(),
            focus,
            end,
            scroll: ScrollHandle::new(),
            drawn: Drawn::default(),
            chosen: HashMap::new(),
            typed: HashMap::new(),
            typing: Vec::new(),
            _subscriptions: subscriptions,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.questions.is_empty()
    }

    /// Shows the open questions of a chat, the oldest first. True when the last one is gone and the
    /// focus was in the card.
    pub fn show(
        &mut self,
        (chat, folder): (&str, &str),
        questions: &[Question],
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        if self.chat == chat && self.questions == questions {
            return false;
        }
        let first = |questions: &[Question]| questions.first().map(asked);
        let is_new = self.chat != chat || first(&self.questions) != first(questions);
        (self.chat, self.folder) = (chat.to_string().into(), folder.to_string());
        self.questions = questions.to_vec();
        if is_new {
            self.since = Instant::now();
            self.scroll = ScrollHandle::new();
            let question = questions.first();
            let begun = question.map(|q| self.data.update(cx, |data, _| data.begun.of(chat, q)));
            let mut begun = begun.unwrap_or_default();
            self.chosen = begun.chosen;
            self.typed.clear();
            self.typing.clear();
            for field in question.map(|q| q.fields.as_slice()).unwrap_or_default() {
                if field.other || field.options.is_empty() {
                    let typed = begun.typed.remove(&field.id).unwrap_or_default();
                    self.add_input(field, typed, window, cx);
                }
            }
        }
        cx.notify();
        self.questions.is_empty() && self.focus.contains_focused(window, cx)
    }

    fn add_input(&mut self, field: &Field, typed: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| {
            let end = typed.len();
            let mut input = InputState::new(window, cx)
                .masked(field.secret)
                .placeholder("Type an answer")
                .default_value(typed);
            // The user goes on behind it.
            input.set_selected_range(end..end, cx);
            input
        });
        // A letter that is still being composed is no change, but it is in the field.
        self.typing
            .push(cx.observe(&input, |this: &mut Self, _, cx| this.keep(cx)));
        self.typing
            .push(cx.subscribe(&input, |this: &mut Self, _, event: &InputEvent, cx| {
                // Typed and sent, like a message. With more fields the button says it is complete.
                let is_only = this.questions.first().is_some_and(|q| q.fields.len() == 1);
                match event {
                    InputEvent::PressEnter { .. } if is_only => this.send_fields(cx),
                    _ => cx.notify(),
                }
            }));
        self.typed.insert(field.id.clone(), input);
    }

    fn choose(&mut self, field: &str, to: Chosen, window: &mut Window, cx: &mut Context<Self>) {
        self.chosen.insert(field.to_string(), to);
        // The arrow keys choose what they pass: from there Tab goes into the field.
        let types = to == Chosen::Other && !window.last_input_was_keyboard();
        if let Some(input) = self.typed.get(field).filter(|_| types) {
            input.update(cx, |input, cx| input.focus(window, cx));
        }
        self.keep(cx);
        cx.notify();
    }

    /// Leaves what is filled in with the chats, at every change: the window can close any time.
    fn keep(&self, cx: &mut Context<Self>) {
        let Some(question) = self.questions.first() else { return };
        let typed =
            |(field, input): (&String, &Entity<InputState>)| (field.clone(), input.read(cx).value().to_string());
        let filled = Filled {
            chosen: self.chosen.clone(),
            typed: self
                .typed
                .iter()
                .map(typed)
                .filter(|(_, text)| !text.is_empty())
                .collect(),
        };
        let chat = self.chat.clone();
        self.data.update(cx, |data, _| data.begun.keep(chat, question, filled));
    }

    fn send(&mut self, answer: Answer, cx: &mut Context<Self>) {
        let Some(question) = self.questions.first() else { return };
        if self.since.elapsed() < SETTLE {
            return;
        }
        let (chat, id) = (self.chat.clone(), question.id.clone());
        self.data.update(cx, |data, cx| data.answer(&chat, id, answer, cx));
    }

    /// The card has the focus, and none of its controls.
    fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window) || self.end.is_focused(window)
    }

    fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let is_plain = !event.is_held && !event.keystroke.modifiers.modified();
        if !is_plain || !self.is_focused(window) {
            return;
        }
        let choice = self.questions.first().and_then(|q| of_key(&event.keystroke.key, q));
        if let Some(choice) = choice.cloned() {
            cx.stop_propagation();
            if is_yes(&choice) && is_cut(&self.scroll) {
                self.go_on(cx);
                self.since = Instant::now();
            } else {
                self.send(Answer::Choice(choice.id), cx);
            }
        }
    }

    /// Shows what comes next in the body.
    fn go_on(&self, cx: &mut Context<Self>) {
        let (at, end, seen) = (self.scroll.offset(), self.scroll.max_offset(), self.scroll.bounds());
        let is_over = !self.questions.first().is_some_and(has_controls);
        let line = if is_over { MORE } else { Pixels::ZERO };
        let by = step(&self.drawn.borrow(), seen.top(), seen.bottom() - line);
        self.scroll.set_offset(point(at.x, (at.y - by).max(-end.y)));
        cx.notify();
    }

    /// What is filled in for every field; `None` while something is missing.
    fn filled(&self, fields: &[Field], cx: &Context<Self>) -> Option<Vec<(String, Vec<String>)>> {
        filled(fields, |field| match self.chosen.get(&field.id) {
            Some(Chosen::Option(ix)) => field.options.get(*ix).map(|o| o.label.clone()),
            None if !field.options.is_empty() => None,
            _ => {
                let typed = self.typed.get(&field.id)?.read(cx).value().trim().to_string();
                (!typed.is_empty()).then_some(typed)
            }
        })
    }

    fn send_fields(&mut self, cx: &mut Context<Self>) {
        let fields = self.questions.first().map(|q| q.fields.clone()).unwrap_or_default();
        if let Some(answers) = self.filled(&fields, cx) {
            self.send(Answer::Fields(answers), cx);
        }
    }

    // ---------------------------------------------------------------- parts

    fn head(&self, question: &Question, p: &Palette) -> AnyElement {
        let count = self.questions.len();
        h_flex()
            .w_full()
            .items_start()
            .gap(theme::SM)
            .child(
                h_flex()
                    .flex_none()
                    .h(px(20.))
                    .child(style::dot("question-dot", style::Live::NeedsYou, px(7.), p)),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .text_size(theme::MESSAGE)
                    .line_height(px(20.))
                    .font_weight(FontWeight::MEDIUM)
                    .line_clamp(3)
                    .child(first_line(&title(question))),
            )
            .when(count > 1, |s| {
                s.child(
                    div()
                        .flex_none()
                        .line_height(px(20.))
                        .text_size(theme::LABEL)
                        .text_color(p.dim)
                        .child(format!("1 of {count}")),
                )
            })
            .into_any_element()
    }

    /// What it is about: the reason, the command, the change, an address, the fields.
    fn body(&self, question: &Question, p: &Palette, cx: &Context<Self>) -> Vec<AnyElement> {
        let mono = theme::mono(cx);
        let lines = |part: Div| noted(part, Unit::Line, &self.drawn).into_any_element();
        let small = |text: SharedString| div().w_full().text_size(theme::CAPTION).child(text);
        let some = |text: &Option<String>| text.clone().filter(|t| !t.trim().is_empty());
        let mut body = Vec::new();
        let whole = title(question);
        if !fits(&whole) {
            body.push(lines(small(whole)));
        }
        let quiet = |text: String| lines(small(text.into()).text_color(p.dim));
        body.extend(asker(question).map(quiet));
        body.extend(some(&question.reason).map(quiet));
        if let Some(command) = some(&question.command) {
            let command = code(readable(command).into(), mono.clone(), p);
            body.push(lines(command.text_color(p.ink)));
        }
        if let Some(folder) = elsewhere(question, &self.folder) {
            // Whole, however long it is: the answer counts for this folder.
            let icon = h_flex()
                .flex_none()
                .h(px(16.))
                .child(icons::dense::folder().size(px(12.)));
            let folder = div().flex_1().min_w_0().child(folder);
            let folder = h_flex().items_start().gap(theme::XS).child(icon).child(folder);
            let small = div().text_size(theme::LABEL).line_height(px(16.));
            body.push(lines(small.text_color(p.dim).child(folder)));
        }
        if !question.files.is_empty() {
            body.push(lines(files(&question.files, p)));
        }
        if let Some(change) = some(&question.diff) {
            body.push(lines(diff(&change, mono, p)));
        }
        body.extend(some(&question.url).map(|url| address(url, &self.drawn, p)));
        body.extend(question.fields.iter().map(|field| self.field(field, p, cx)));
        body
    }

    fn field(&self, field: &Field, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let chosen = self.chosen.get(&field.id).copied();
        let typed = |indent: Pixels| {
            let input = self.typed.get(&field.id)?;
            Some(div().w_full().pl(indent).child(Input::new(input).small()))
        };
        let option = |to: Chosen, label: SharedString, text: &str| {
            let (hover, on, text) = (p.hover, chosen == Some(to), text.trim().to_string());
            Radio::new(SharedString::from(format!("option-{}-{to:?}", field.id)))
                .small()
                .accessibility_label(label.clone())
                .w_full()
                .pl(theme::SM)
                .pr(theme::SM + CIRCLE)
                .py(theme::ICON_GAP)
                .rounded(theme::RADIUS_BUTTON)
                .cursor_pointer()
                .when(on, |s| s.bg(p.list_active))
                .when(!on, |s| s.hover(move |s| s.bg(hover)))
                .text_size(theme::CAPTION)
                .child(noted(div().child(label), Unit::Option, &self.drawn))
                .when(!text.is_empty(), |s| {
                    s.aria_description(text.clone()).child(
                        div()
                            .text_size(theme::LABEL)
                            .line_height(px(16.))
                            .text_color(p.dim)
                            .child(text),
                    )
                })
        };
        let (id, count) = (field.id.clone(), field.options.len());
        let options = field.options.iter().enumerate();
        let options = options.map(|(ix, o)| option(Chosen::Option(ix), o.label.clone().into(), &o.description));
        let other = field.other.then(|| option(Chosen::Other, "Something else".into(), ""));
        let options = RadioGroup::vertical(SharedString::from(format!("options-{id}")))
            .flex_none()
            .gap(px(2.))
            .selected_index(chosen.map(|chosen| chosen.place(count)))
            .children(options.chain(other))
            .on_click(cx.listener(move |this, place: &usize, window, cx| {
                this.choose(&id, Chosen::at(*place, count), window, cx);
            }));
        let words = v_flex()
            .gap(px(2.))
            .children((!field.header.is_empty()).then(|| {
                div()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(field.header.clone())
            }))
            .children((!field.question.is_empty()).then(|| {
                div()
                    .pb(theme::XS)
                    .text_size(theme::CAPTION)
                    .child(field.question.clone())
            }));
        v_flex()
            .id(SharedString::from(format!("field-{}", field.id)))
            .role(Role::Group)
            .aria_label(format!("{} {}", field.header, field.question).trim().to_string())
            .w_full()
            .gap(px(2.))
            .when(!field.header.is_empty() || !field.question.is_empty(), |s| {
                s.child(noted(div().child(words), Unit::Question, &self.drawn))
            })
            .when(count > 0, |s| {
                s.child(options)
                    .children(typed(theme::SM + CIRCLE).filter(|_| chosen == Some(Chosen::Other)))
            })
            .when(count == 0, |s| s.children(typed(Pixels::ZERO)))
            .into_any_element()
    }

    /// The line over the end of the body, as long as there is more below it. The body is laid out first, so
    /// the line is right in the first frame already, whatever the size of the window. Where it should have a
    /// place of its own under the body and `has_place` says otherwise, the next frame has it right.
    fn more(&self, has_place: bool, p: &Palette, cx: &Context<Self>) -> impl IntoElement {
        let (scroll, drawn, card) = (self.scroll.clone(), self.drawn.clone(), cx.entity());
        let has_controls = self.questions.first().is_some_and(has_controls);
        let (surface, dim) = (p.surface, p.dim);
        let go_on = cx.listener(|this, event: &ClickEvent, window, cx| {
            this.go_on(cx);
            // The line goes at the end, and would take the focus with it.
            if matches!(event, ClickEvent::Keyboard(_)) && !is_cut(&this.scroll) {
                window.focus(&this.end, cx);
            }
        });
        canvas(
            move |bounds, window, cx| {
                if has_place != (has_controls && scrolls(&scroll)) {
                    cx.defer(move |cx| card.update(cx, |_, cx| cx.notify()));
                }
                let words = is_cut(&scroll).then(|| below(&drawn.borrow(), bounds.top()))?;
                let button = Button::new("question-more")
                    .icon(icons::dense::chevron_down().size(px(12.)))
                    .label(words)
                    .ghost()
                    // As high as the line it fills ([`MORE`]): the least height for a click.
                    .dense()
                    .w_full()
                    .rounded(theme::RADIUS_BUTTON)
                    .text_color(dim)
                    .on_click(go_on);
                let line = h_flex().size_full().block_mouse_except_scroll().bg(surface);
                let mut line = line.child(button).into_any_element();
                line.prepaint_as_root(bounds.origin, bounds.size.into(), window, cx);
                Some(line)
            },
            |_, line, window, cx| {
                if let Some(mut line) = line {
                    line.paint(window, cx);
                }
            },
        )
        .absolute()
        .left_0()
        .bottom_0()
        .w_full()
        .h(MORE)
    }

    fn buttons(&self, question: &Question, p: &Palette, cx: &Context<Self>) -> AnyElement {
        let sending = self.data.read(cx).is_sending(&self.chat);
        let has_fields = !question.fields.is_empty();
        let answer = has_fields.then(|| {
            Button::new(SharedString::from(format!("answer-{}", question.id)))
                .label("Answer")
                .primary()
                .small()
                .rounded(theme::RADIUS_BUTTON)
                .disabled(sending || self.filled(&question.fields, cx).is_none())
                .on_click(cx.listener(|this, event, _, cx| {
                    if composer::is_own_click(event) {
                        this.send_fields(cx);
                    }
                }))
        });
        let choices = choices(question).into_iter().enumerate().map(|(ix, choice)| {
            let (id, label) = (choice.id.clone(), choice.label.replace('`', ""));
            // The question in the name: a button that has the focus does not pass it on to the next one.
            // What is allowed for good can be long, and is never cut: such a button has more lines.
            Button::new(SharedString::from(format!("choice-{}-{}", question.id, choice.id)))
                .small()
                .max_w_full()
                .h_auto()
                .min_h(px(24.))
                .py(px(3.))
                .rounded(theme::RADIUS_BUTTON)
                .disabled(sending)
                .when(choice.id == "accept_always", |s| s.tooltip(ALWAYS))
                .accessibility_label(label.clone())
                .child(
                    h_flex()
                        .min_w_0()
                        .items_start()
                        .gap(theme::ICON_GAP)
                        .when(!has_fields && ix < 9, |s| {
                            s.child(
                                div()
                                    .flex_none()
                                    .text_color(p.dim)
                                    .font_features(theme::tabular())
                                    .child((ix + 1).to_string()),
                            )
                        })
                        .child(div().min_w_0().whitespace_normal().child(label)),
                )
                .on_click(cx.listener(move |this, event, _, cx| {
                    if composer::is_own_click(event) {
                        this.send(Answer::Choice(id.clone()), cx);
                    }
                }))
        });
        h_flex()
            .w_full()
            .min_w_0()
            .flex_wrap()
            .gap(theme::ICON_GAP)
            .children(answer)
            .children(choices)
            .into_any_element()
    }
}

impl Begun {
    /// What was begun for a question. What another one of the chat got is dropped: that one is gone, and it
    /// may have been a password.
    fn of(&mut self, chat: &str, question: &Question) -> Filled {
        self.0.retain(|id, (of, _)| id != chat || *of == asked(question));
        self.0.get(chat).map(|(_, filled)| filled.clone()).unwrap_or_default()
    }

    fn keep(&mut self, chat: SharedString, question: &Question, filled: Filled) {
        if filled == Filled::default() {
            self.0.remove(&chat);
        } else {
            self.0.insert(chat, (asked(question), filled));
        }
    }

    /// Forgets the answers to what is not asked any more.
    pub fn follow(&mut self, chats: &[Thread]) {
        let waits = |id: &SharedString| chats.iter().any(|chat| chat.is_waiting() && chat.id == id.as_ref());
        self.0.retain(|id, _| waits(id));
    }
}

fn asked(question: &Question) -> Asked {
    (question.id.clone(), question.at)
}

impl Part {
    /// How much of it ends below an edge. What the edge cuts counts too.
    fn below(&self, edge: Pixels) -> f32 {
        // The room around a text is no line of it.
        let all = (self.place.size.height / self.each + 0.01).floor().max(1.);
        ((self.place.bottom() - edge) / self.each - 0.01).ceil().clamp(0., all)
    }

    /// Where the first of that begins.
    fn next(&self, edge: Pixels) -> Option<Pixels> {
        let below = self.below(edge);
        (below > 0.).then(|| self.place.bottom() - self.each * below)
    }
}

/// Remembers where the children of an element are drawn.
fn noted(element: Div, unit: Unit, drawn: &Drawn) -> Div {
    let drawn = drawn.clone();
    element.on_children_prepainted(move |children, window, _| {
        let text = window.text_style();
        let line = window.pixel_snap(text.line_height.to_pixels(text.font_size, window.rem_size()));
        drawn.borrow_mut().extend(children.into_iter().map(|place| Part {
            unit,
            place,
            each: if unit == Unit::Line { line } else { place.size.height },
        }));
    })
}

/// The body is longer than its room, wherever it stands.
fn scrolls(scroll: &ScrollHandle) -> bool {
    scroll.max_offset().y > px(0.5)
}

/// There is more of the body below what is in sight.
fn is_cut(scroll: &ScrollHandle) -> bool {
    scroll.max_offset().y + scroll.offset().y > px(0.5)
}

/// What is below an edge, in words. A question nobody has read yet says more than its lines.
fn below(drawn: &[Part], edge: Pixels) -> String {
    let count = |of: Unit| -> f32 {
        let parts = drawn.iter().filter(|part| part.unit == of);
        parts.map(|part| part.below(edge)).sum()
    };
    let units = [
        (Unit::Question, "more question"),
        (Unit::Option, "more option"),
        (Unit::Line, "more line"),
    ];
    let mut found = units.into_iter().map(|(unit, word)| (count(unit) as i64, word));
    let (count, word) = found.find(|(count, _)| *count > 0).unwrap_or((1, "more line"));
    widgets::counted(count, word)
}

/// How far the body moves to show what comes next, from the first line on that was not whole in sight.
fn step(drawn: &[Part], top: Pixels, edge: Pixels) -> Pixels {
    let next = drawn.iter().filter_map(|part| part.next(edge)).min();
    // Where not even a line fits, it goes on all the same.
    (next.unwrap_or(edge) - top).max(STEP)
}

/// There are fields or buttons in the body. The line about the rest needs a place of its own then: over the end
/// of the body it would hide the one that has the keyboard.
fn has_controls(question: &Question) -> bool {
    !question.fields.is_empty() || question.url.is_some()
}

/// What a screen reader says of the card in a chat that works in `folder`: the card has it only as text.
fn spoken(question: &Question, folder: &str) -> String {
    let texts = [
        Some(title(question).to_string()),
        asker(question),
        question.reason.clone(),
        question.command.clone(),
        elsewhere(question, folder),
        question.url.clone(),
    ];
    let files = question.files.iter();
    let files = files.map(|file| format!("{} {}", changed(file), file.path).trim().to_string());
    let all = texts.into_iter().flatten().chain(files);
    all.filter(|text| !text.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// The question, without the marks of a command in it.
fn title(question: &Question) -> SharedString {
    let title = question.title.replace('`', "");
    if !title.trim().is_empty() {
        return title.into();
    }
    match question.kind.as_str() {
        "command" => "Codex wants to run a command",
        "edit" => "Codex wants to change files",
        "permissions" => "Codex asks for more access",
        _ => "Codex asks you",
    }
    .into()
}

/// Who asks, when Codex has given a part of the work to an agent.
fn asker(question: &Question) -> Option<String> {
    let agent = question.asked_by()?;
    Some(format!("The agent \"{agent}\" asks this."))
}

/// The folder it is about, when that is not `folder`, the one of the chat.
fn elsewhere(question: &Question, folder: &str) -> Option<String> {
    let cwd = question.cwd.as_deref().filter(|cwd| !cwd.trim().is_empty())?;
    (cwd != folder).then(|| format!("in {}", style::tilde(cwd)))
}

/// The part of a question that stands over the card.
fn first_line(title: &str) -> SharedString {
    let line = title.lines().map(str::trim).find(|line| !line.is_empty());
    line.unwrap_or_default().to_string().into()
}

/// Whether that is all of it.
fn fits(title: &str) -> bool {
    title.trim().lines().count() <= 1 && title.chars().count() <= TITLE
}

/// What is asked about, one value a line where it is the arguments of a tool.
fn readable(command: String) -> String {
    let args = serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(&command);
    let lines = args.ok().and_then(|args| serde_json::to_string_pretty(&args).ok());
    lines.unwrap_or(command)
}

/// The answers drawn as buttons. With fields, "Answer" stands for the one that accepts.
fn choices(question: &Question) -> Vec<&Choice> {
    let stands = |choice: &&Choice| question.fields.is_empty() || choice.id != ACCEPT;
    question.choices.iter().filter(stands).collect()
}

/// An answer that lets Codex do something.
fn is_yes(choice: &Choice) -> bool {
    !choice.id.starts_with("decline") && choice.id != "cancel"
}

/// The answer a digit gives: 1 is the first one. None with fields, whose answers are typed.
fn of_key<'a>(key: &str, question: &'a Question) -> Option<&'a Choice> {
    let digit: usize = key.parse().ok().filter(|digit| (1..=9).contains(digit))?;
    let choices = choices(question);
    choices.get(digit - 1).copied().filter(|_| question.fields.is_empty())
}

/// The answers of all fields. One with options needs one of them; one that is only typed can stay
/// empty as long as something is said at all.
fn filled(fields: &[Field], value: impl Fn(&Field) -> Option<String>) -> Option<Vec<(String, Vec<String>)>> {
    let mut answers = Vec::with_capacity(fields.len());
    for field in fields {
        let value = value(field);
        if value.is_none() && !field.options.is_empty() {
            return None;
        }
        answers.push((field.id.clone(), value.into_iter().collect::<Vec<String>>()));
    }
    let says_something = answers.iter().any(|(_, value)| !value.is_empty());
    says_something.then_some(answers)
}

/// What a change does to a file, where it is more than a change.
fn changed(file: &ChangedFile) -> &'static str {
    match file.kind.as_str() {
        "added" => "new",
        "deleted" => "deleted",
        "renamed" => "renamed",
        _ => "",
    }
}

/// The files a change is about, with what it adds and takes out: all of them, for a yes counts for each.
fn files(files: &[ChangedFile], p: &Palette) -> Div {
    let rows = files.iter().map(|file| {
        let (word, (folder, name)) = (changed(file), style::in_folder(&file.path));
        // Nothing of the path is cut: a folder that has no room beside the name goes below it.
        let path = h_flex()
            .flex_1()
            .min_w_0()
            .flex_wrap()
            .gap_x(theme::SM)
            .child(div().max_w_full().child(name.to_string()))
            .when(!folder.is_empty(), |s| {
                let folder = div().max_w_full().text_color(p.dim).child(folder.to_string());
                s.child(folder.text_size(theme::LABEL))
            });
        h_flex()
            .w_full()
            .items_start()
            .gap(theme::SM)
            .child(path)
            .when(!word.is_empty(), |s| {
                s.child(div().flex_none().text_color(p.dim).child(word))
            })
            .when(file.added + file.removed > 0, |s| {
                s.child(
                    div()
                        .flex_none()
                        .text_color(p.success)
                        .child(format!("+{}", file.added)),
                )
                .child(div().flex_none().text_color(p.bad).child(format!("−{}", file.removed)))
            })
    });
    v_flex()
        .w_full()
        .gap(px(2.))
        .text_size(theme::CAPTION)
        .line_height(px(18.))
        .font_features(theme::tabular())
        .children(rows)
}

/// An address a server asks to open: shown whole, and opened only by a click.
fn address(url: String, drawn: &Drawn, p: &Palette) -> AnyElement {
    let is_web = url.starts_with("https://") || url.starts_with("http://");
    let (copied, opened) = (url.clone(), url.clone());
    let whole = div().w_full().text_size(theme::CAPTION).text_color(p.ink).child(url);
    v_flex()
        .w_full()
        .gap(theme::ICON_GAP)
        .child(noted(whole, Unit::Line, drawn))
        .child(
            h_flex()
                .gap(theme::ICON_GAP)
                .when(is_web, |s| {
                    s.child(
                        Button::new("question-open")
                            .label("Open in the browser")
                            .small()
                            .rounded(theme::RADIUS_BUTTON)
                            .on_click(move |_, _, cx| cx.open_url(&opened)),
                    )
                })
                .child(
                    Button::new("question-copy")
                        .label("Copy the address")
                        .ghost()
                        .small()
                        .rounded(theme::RADIUS_BUTTON)
                        .on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))),
                ),
        )
        .into_any_element()
}

/// The most of a window that what is asked about takes: some of the conversation stays in sight.
fn body_height(window: Pixels) -> Pixels {
    (window * 0.5 - px(170.)).clamp(px(120.), px(360.))
}

impl Render for QuestionCard {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        self.drawn = Drawn::default();
        let Some(question) = self.questions.first() else {
            return div().into_any_element();
        };
        let focused = self.is_focused(window);
        // As the last frame had it: `more` asks for another one where that is wrong.
        let has_place = has_controls(question) && scrolls(&self.scroll);
        column(
            v_flex()
                .id("question")
                .role(Role::Group)
                .aria_label(spoken(question, &self.folder))
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::key))
                .w_full()
                .max_h_full()
                .p(theme::MD)
                .gap(px(10.))
                .rounded(theme::RADIUS_CARD)
                .border_1()
                .border_color(if focused { p.accent } else { p.line_strong })
                .bg(p.surface)
                .child(self.head(question, &p))
                .child(
                    v_flex()
                        .relative()
                        .w_full()
                        .min_h_0()
                        .when(has_place, |s| s.pb(MORE))
                        .child(
                            v_flex()
                                .relative()
                                .w_full()
                                .min_h_0()
                                .child(
                                    v_flex()
                                        .id("question-body")
                                        .w_full()
                                        .max_h(body_height(window.viewport_size().height))
                                        .overflow_y_scroll()
                                        .track_scroll(&self.scroll)
                                        .gap(theme::SM)
                                        .children(self.body(question, &p, cx)),
                                )
                                .vertical_scrollbar(&self.scroll),
                        )
                        .child(self.more(has_place, &p, cx))
                        .child(div().absolute().track_focus(&self.end)),
                )
                .child(self.buttons(question, &p, cx)),
        )
        // Where the window has no room for all, the body gives way and not the message box.
        .min_h_0()
        .items_stretch()
        .pb(theme::SM)
        .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::api::models::from_value;

    fn question(value: serde_json::Value) -> Question {
        from_value(&value)
    }

    fn asks() -> Question {
        question(
            json!({"id": "q1", "kind": "command", "title": "Run this command?", "choices": [
            {"id": "accept", "label": "Yes"}, {"id": "accept_session", "label": "Yes, and for this chat"},
            {"id": "decline", "label": "No, go on without it"}, {"id": "cancel", "label": "No, and stop"}]}),
        )
    }

    #[test]
    fn a_digit_is_the_answer_at_its_place() {
        let asks = asks();
        let of = |key: &str| of_key(key, &asks).map(|c| c.id.as_str());
        assert_eq!(of("1"), Some("accept"));
        assert_eq!(of("4"), Some("cancel"));
        for key in ["0", "5", "9", "enter", "space", "y", "", "11"] {
            assert_eq!(of(key), None, "{key:?}");
        }
    }

    fn filled_in(field: &str, chosen: Option<Chosen>, typed: &str) -> Filled {
        Filled {
            chosen: chosen.map(|chosen| (field.to_string(), chosen)).into_iter().collect(),
            typed: HashMap::from([(field.to_string(), typed.to_string())]),
        }
    }

    #[test]
    fn a_begun_answer_waits_for_its_question() {
        let asked = question(json!({ "id": "q1", "kind": "choice", "at": 5 }));
        let answer = filled_in("name", Some(Chosen::Other), "release-");
        let mut begun = Begun::default();
        begun.keep("a".into(), &asked, answer.clone());
        begun.keep("b".into(), &asked, filled_in("name", None, "x"));
        assert!(begun.of("a", &asked) == answer);
        assert!(begun.of("a", &asked) == answer, "a card that is made anew finds it too");
        assert!(begun.of("c", &asked) == Filled::default());
        begun.keep("a".into(), &asked, Filled::default());
        assert_eq!(begun.0.len(), 1, "nothing is kept of an empty field");
    }

    #[test]
    fn a_begun_answer_goes_with_its_question() {
        let chat = |id: &str, state: &str| Thread {
            id: id.into(),
            state: state.into(),
            ..Default::default()
        };
        let asked = question(json!({ "id": "q1", "at": 5 }));
        let mut begun = Begun::default();
        for id in ["waits", "goes on", "closed"] {
            begun.keep(id.into(), &asked, filled_in("name", None, "x"));
        }
        begun.follow(&[chat("waits", "waiting"), chat("goes on", "running")]);
        assert_eq!(begun.0.keys().collect::<Vec<_>>(), ["waits"]);
        // Another question of the chat, and one that has the same id after the daemon was started anew.
        for other in [json!({ "id": "q2", "at": 5 }), json!({ "id": "q1", "at": 9 })] {
            begun.keep("waits".into(), &asked, filled_in("name", None, "x"));
            assert!(begun.of("waits", &question(other)) == Filled::default());
            assert!(begun.0.is_empty(), "it may be a password");
        }
    }

    /// Texts below each other, 10 px apart: the unit, the lines, and the height of one.
    fn drawn(parts: &[(Unit, usize, f32)]) -> Vec<Part> {
        let mut top = 0.;
        let parts = parts.iter().map(|(unit, lines, each)| {
            let height = *lines as f32 * each;
            let place = Bounds::new(point(px(0.), px(top)), gpui::size(px(300.), px(height)));
            top += height + 10.;
            Part {
                unit: *unit,
                place,
                each: px(*each),
            }
        });
        parts.collect()
    }

    #[test]
    fn the_card_says_how_much_is_below() {
        let command = drawn(&[(Unit::Line, 1, 19.5), (Unit::Line, 11, 18.5)]);
        let at = |edge: f32| below(&command, px(edge));
        // The command begins at 29.5: a line that is cut counts as one that is not seen.
        assert_eq!(at(29.5 + 7. * 18.5), "4 more lines");
        assert_eq!(at(29.5 + 7. * 18.5 - 1.), "5 more lines");
        assert_eq!(at(29.5 + 10. * 18.5), "1 more line");
        assert_eq!(at(0.), "12 more lines", "the reason too");
        let end = px(29.5 + 11. * 18.5);
        assert!(command.iter().all(|part| part.below(end) == 0.));
        // Only the room under the last text, or a button, is hidden: never "0 more lines".
        assert_eq!(below(&command, end), "1 more line");
    }

    #[test]
    fn a_question_nobody_read_says_more_than_its_lines() {
        let (words, option) = (Unit::Question, Unit::Option);
        let two = drawn(&[
            (words, 1, 40.),
            (option, 1, 18.),
            (option, 1, 18.),
            (words, 1, 40.),
            (option, 1, 18.),
        ]);
        assert_eq!(below(&two, px(60.)), "1 more question");
        assert_eq!(below(&two[..3], px(60.)), "2 more options");
        assert_eq!(below(&two[..3], px(68.)), "1 more option");
    }

    #[test]
    fn the_room_over_a_file_name_is_no_line() {
        let place = Bounds::new(point(px(0.), px(100.)), gpui::size(px(300.), px(26.5)));
        let name = Part {
            unit: Unit::Line,
            place,
            each: px(18.5),
        };
        assert_eq!(name.below(px(50.)), 1.);
        assert_eq!(name.next(px(50.)), Some(px(108.)));
        assert_eq!(name.next(px(126.5)), None);
    }

    #[test]
    fn the_card_goes_on_with_the_line_it_cut() {
        let command = drawn(&[(Unit::Line, 40, 18.5)]);
        let step = |drawn: &[Part], edge: f32| step(drawn, Pixels::ZERO, px(edge));
        // Six whole lines and a part of the seventh are in sight.
        assert_eq!(step(&command, 6. * 18.5 + 5.), px(6. * 18.5));
        assert_eq!(step(&command, 6.), STEP, "less than a line fits");
        assert_eq!(step(&[], 116.), px(116.));
    }

    #[test]
    fn a_screen_reader_says_what_the_card_is_about() {
        let mut command = asks();
        (command.reason, command.command) = (Some("The release needs it.".into()), Some("git push".into()));
        assert_eq!(
            spoken(&command, "/w"),
            "Run this command?\nThe release needs it.\ngit push"
        );
        (command.agent, command.cwd) = (Some("helper".into()), Some("/other".into()));
        assert_eq!(
            spoken(&command, "/w"),
            "Run this command?\nThe agent \"helper\" asks this.\nThe release needs it.\ngit push\nin /other"
        );
        assert!(
            !spoken(&command, "/other").contains("in /other"),
            "the chat's own folder"
        );
        let change = question(
            json!({ "kind": "edit", "title": "Make this change?", "command": "", "files": [
            { "path": "src/lib.rs", "kind": "changed" }, { "path": "src/old.rs", "kind": "deleted" }] }),
        );
        assert_eq!(
            spoken(&change, "/w"),
            "Make this change?\nsrc/lib.rs\ndeleted src/old.rs"
        );
    }

    #[test]
    fn something_else_is_the_last_option() {
        let places = [Chosen::Option(0), Chosen::Option(1), Chosen::Other];
        for (place, chosen) in places.into_iter().enumerate() {
            assert_eq!((Chosen::at(place, 2), chosen.place(2)), (chosen, place));
        }
    }

    #[test]
    fn the_line_about_the_rest_hides_no_field_and_no_button() {
        assert!(!has_controls(&asks()));
        assert!(has_controls(&question(json!({ "fields": [{ "id": "name" }] }))));
        assert!(has_controls(&question(json!({ "url": "https://example.com" }))));
    }

    #[test]
    fn only_a_yes_waits_until_all_is_seen() {
        let yes = |id: &str| {
            is_yes(&Choice {
                id: id.into(),
                ..Default::default()
            })
        };
        assert!(
            ["accept", "accept_session", "accept_always", "something new"]
                .into_iter()
                .all(yes)
        );
        assert!(!["decline", "decline_always", "cancel"].into_iter().any(yes));
    }

    #[test]
    fn what_is_typed_is_no_answer_by_digit() {
        let asks = question(json!({"id": "q2", "fields": [{"id": "a", "question": "How many?"}],
            "choices": [{"id": "accept", "label": "Answer"}, {"id": "decline", "label": "No"}]}));
        assert_eq!(of_key("1", &asks), None);
        let labels: Vec<&str> = choices(&asks).iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["No"], "the button under the fields answers");
    }

    #[test]
    fn fields_are_sent_when_they_say_something() {
        let asks = question(json!({"fields": [
            {"id": "db", "options": [{"label": "Postgres"}, {"label": "SQLite"}], "other": true},
            {"id": "note"}]}));
        let with = |values: &[(&str, &str)]| {
            filled(&asks.fields, |field| {
                let value = values.iter().find(|(id, _)| *id == field.id);
                value.map(|(_, value)| value.to_string())
            })
        };
        assert_eq!(with(&[]), None);
        assert_eq!(with(&[("note", "fast")]), None, "an option is missing");
        let empty: Vec<String> = Vec::new();
        assert_eq!(
            with(&[("db", "Postgres")]),
            Some(vec![("db".into(), vec!["Postgres".into()]), ("note".into(), empty)])
        );
        let typed = question(json!({"fields": [{"id": "key", "secret": true}]}));
        assert_eq!(filled(&typed.fields, |_| None), None, "nothing was typed");
        assert!(filled(&typed.fields, |_| Some("x".into())).is_some());
    }

    #[test]
    fn the_arguments_of_a_tool_stand_below_each_other() {
        let args = r#"{"repo":"a/b","labels":["bug"]}"#;
        assert_eq!(
            readable(args.into()),
            "{\n  \"repo\": \"a/b\",\n  \"labels\": [\n    \"bug\"\n  ]\n}"
        );
        for command in ["npm test", "[ -f a ]", "{ echo; }", "42", "\"text\""] {
            assert_eq!(readable(command.into()), command, "stays as it is");
        }
    }

    #[test]
    fn a_long_question_is_whole_in_the_card() {
        for short in ["Run this command?", "  Sign in to go on.\n"] {
            assert!(fits(short), "{short:?}");
        }
        let long = "Allow it? ".repeat(20);
        let lines = "\n Sign in\nThen come back.";
        assert_eq!((fits(&long), fits(lines)), (false, false));
        assert_eq!(first_line(lines), "Sign in");
    }

    #[test]
    fn a_question_always_has_words() {
        assert_eq!(title(&asks()), "Run this command?");
        assert_eq!(title(&question(json!({"title": "Run `npm test`?"}))), "Run npm test?");
        assert_eq!(title(&question(json!({"kind": "edit"}))), "Codex wants to change files");
        assert_eq!(title(&Question::default()), "Codex asks you");
        let agent = question(json!({"title": "Run this command?", "agent": "helper"}));
        assert_eq!(asker(&agent).unwrap(), "The agent \"helper\" asks this.");
        assert_eq!(asker(&question(json!({"agent": ""}))), None, "the chat itself");
    }
}
