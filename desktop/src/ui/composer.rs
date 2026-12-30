//! The message box under a conversation: a text area that grows with its text, a quiet line saying
//! what the agent may do, and the buttons its owner gives it. Enter sends, Shift+Enter adds a line.

use std::collections::HashMap;
use std::path::PathBuf;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, AppContext as _, ClickEvent, ClipboardItem, DragMoveEvent, Entity, ExternalPaths,
    InteractiveElement as _, IntoElement, ParentElement as _, PlatformInput, SharedString, Styled as _, Window, div,
    px,
};
use gpui_component::button::Button;
use gpui_component::input::{Textarea, TextareaState};
use gpui_component::{Sizable as _, h_flex, v_flex};

use super::chat::column;
use super::icons;
use crate::theme::{self, Palette};

/// The most rows of the text area.
const ROWS: usize = 10;
/// The same where something over the box needs the room.
const FEW_ROWS: usize = 4;

/// The text area of a composer.
pub fn input(placeholder: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> Entity<TextareaState> {
    let placeholder = placeholder.into();
    cx.new(|cx| {
        TextareaState::new(window, cx)
            .auto_grow(1, ROWS)
            .submit_on_enter(true)
            .placeholder(placeholder)
    })
}

/// Leaves room for what stands over the box, or takes it again.
pub fn leave_room(input: &Entity<TextareaState>, leave: bool, cx: &mut App) {
    let rows = if leave { FEW_ROWS } else { ROWS };
    input.update(cx, |input, cx| input.set_auto_grow(1, rows, cx));
}

/// The text written so far, trimmed.
pub fn text(input: &Entity<TextareaState>, cx: &App) -> String {
    input.read(cx).value().trim().to_string()
}

/// Empties the text area.
pub fn clear(input: &Entity<TextareaState>, window: &mut Window, cx: &mut App) {
    put(input, String::new(), window, cx);
}

/// Gives the text area another text, with the cursor behind it: there the user goes on writing.
pub fn put(input: &Entity<TextareaState>, text: String, window: &mut Window, cx: &mut App) {
    let end = text.len();
    input.update(cx, |input, cx| {
        input.set_value(text, window, cx);
        input.set_selected_range(end..end, cx);
    });
}

/// Two texts of one box, the older one first.
fn joined(older: &str, newer: &str) -> String {
    let texts = [older, newer].into_iter().filter(|text| !text.is_empty());
    texts.collect::<Vec<_>>().join("\n\n")
}

/// The button that ends a run. It takes the place of the one that started it.
pub fn stop_button(id: &'static str, on_stop: impl Fn(&mut App) + 'static) -> Button {
    Button::new(id)
        .label("Stop")
        .icon(icons::dense::stop().size(px(12.)))
        .small()
        .rounded(theme::RADIUS_BUTTON)
        .on_click(move |event, _, cx| {
            if is_own_click(event) {
                on_stop(cx);
            }
        })
}

/// Not the second half of a double click, which was meant for the button that was there before.
pub fn is_own_click(event: &ClickEvent) -> bool {
    event.click_count() < 2
}

/// A text the daemon did not take, on its way back to the box it was written in.
pub struct Unsent {
    /// The issue or the review it was for; `None`: the review it was to start.
    pub to: Option<SharedString>,
    pub text: String,
}

impl Unsent {
    /// Puts the text back, in front of what was written since.
    pub fn give_back(&self, input: &Entity<TextareaState>, window: &mut Window, cx: &mut App) {
        put(input, joined(&self.text, &text(input, cx)), window, cx);
    }
}

/// What was written to conversations and not sent, while another one has the box.
#[derive(Debug, Default)]
pub struct Drafts(HashMap<SharedString, String>);

impl Drafts {
    /// Keeps a text for the conversation `of` until its box is shown again.
    pub fn keep(&mut self, of: SharedString, text: &str) {
        let kept = self.0.entry(of).or_default();
        *kept = joined(text, kept);
    }

    fn take(&mut self, of: &str) -> String {
        self.0.remove(of).unwrap_or_default()
    }

    /// Gives the box to another conversation.
    pub fn switch(
        &mut self,
        input: &Entity<TextareaState>,
        (from, to): (Option<SharedString>, Option<&SharedString>),
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some(from) = from {
            self.keep(from, &text(input, cx));
        }
        let draft = to.map(|id| self.take(id)).unwrap_or_default();
        put(input, draft, window, cx);
    }
}

/// A text area without a frame whose text starts at the edge of its box: the component pads its
/// text by 10 px, which would not line up with what is above and below it.
pub fn text_area(input: &Entity<TextareaState>) -> impl IntoElement {
    framed(Textarea::new(input))
}

fn framed(area: Textarea) -> gpui::Div {
    // As a row the component is asked for its smallest width, and wraps all of its text for the
    // answer: with 2,000 pasted lines every letter took half a second.
    let area = area.flex_col().items_stretch();
    div().mx(px(-10.)).child(area.appearance(false).bordered(false))
}

/// Takes what is pasted; false leaves it to the text area.
type OnPaste = Box<dyn Fn(&ClipboardItem, &mut Window, &mut App) -> bool>;
type OnDrop = Box<dyn Fn(&[PathBuf], &mut Window, &mut App)>;

/// What a box has besides its text: files that are pasted or dropped on it.
pub struct Extras {
    /// Over the text.
    pub shown: Option<AnyElement>,
    pub on_paste: OnPaste,
    pub on_drop: OnDrop,
}

/// The box, in the reading column. `note` is drawn on the left of the buttons; with controls on
/// the `left` it has a line of its own, and the buttons go under them where there is no room.
pub fn composer(
    input: &Entity<TextareaState>,
    note: Option<SharedString>,
    left: Vec<AnyElement>,
    actions: Vec<AnyElement>,
    p: &Palette,
) -> AnyElement {
    composer_saying(input, note.map(IntoElement::into_any_element), left, actions, p)
}

/// [`composer`] whose note is more than a quiet line: words in another colour, or with a button.
pub fn composer_saying(
    input: &Entity<TextareaState>,
    note: Option<AnyElement>,
    left: Vec<AnyElement>,
    actions: Vec<AnyElement>,
    p: &Palette,
) -> AnyElement {
    column(boxed(text_area(input).into_any_element(), note, left, actions, p)).into_any_element()
}

/// [`composer`] for a message that can have files.
pub fn composer_with(
    input: &Entity<TextareaState>,
    extras: Extras,
    note: Option<SharedString>,
    left: Vec<AnyElement>,
    actions: Vec<AnyElement>,
    p: &Palette,
) -> AnyElement {
    let Extras {
        shown,
        on_paste,
        on_drop,
    } = extras;
    let area = v_flex()
        .gap(theme::SM)
        .children(shown)
        .child(framed(Textarea::new(input).on_paste(on_paste)))
        .into_any_element();
    let accent = p.accent;
    column(
        boxed(area, note.map(IntoElement::into_any_element), left, actions, p)
            .drag_over::<ExternalPaths>(move |style, _, _, _| style.border_color(accent))
            .on_drag_move(point_again)
            .on_drop(move |files: &ExternalPaths, window, cx| on_drop(files.paths(), window, cx)),
    )
    .into_any_element()
}

/// After a key GPUI takes nothing to be under the pointer until the mouse moves. A file that is dragged
/// into the window does not count as that, and the box would not take it.
fn point_again(files: &DragMoveEvent<ExternalPaths>, window: &mut Window, cx: &mut App) {
    if window.last_input_was_keyboard() {
        let moved = PlatformInput::MouseMove(files.event.clone());
        window.defer(cx, |window, cx| _ = window.dispatch_event(moved, cx));
    }
}

fn boxed(
    area: AnyElement,
    note: Option<AnyElement>,
    left: Vec<AnyElement>,
    actions: Vec<AnyElement>,
    p: &Palette,
) -> gpui::Div {
    let note = div()
        .min_w_0()
        .text_size(theme::LABEL)
        .text_color(p.dim)
        .when_some(note, |s, note| s.child(note));
    let controls = if left.is_empty() {
        let note = note.flex_1().truncate();
        h_flex().gap(theme::SM).child(note).children(actions)
    } else {
        v_flex().gap(theme::SM).child(note).child(
            h_flex()
                .w_full()
                .flex_wrap()
                .gap(theme::SM)
                .child(h_flex().min_w_0().flex_wrap().gap(theme::SM).children(left))
                .child(h_flex().flex_none().ml_auto().gap(theme::SM).children(actions)),
        )
    };
    v_flex()
        .mb(theme::LG)
        .px(theme::MD)
        .pt(px(10.))
        .pb(theme::SM)
        .gap(theme::SM)
        .rounded(theme::RADIUS_CARD)
        .border_1()
        .border_color(p.line_strong)
        .bg(p.surface)
        .child(area)
        .child(controls)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_double_click_on_start_does_not_stop_the_run() {
        let click = |click_count| {
            let up = gpui::MouseUpEvent {
                click_count,
                ..Default::default()
            };
            ClickEvent::Mouse(gpui::MouseClickEvent {
                up,
                ..Default::default()
            })
        };
        assert!(is_own_click(&click(1)));
        assert!(!is_own_click(&click(2)));
        assert!(is_own_click(&ClickEvent::default()), "the keyboard");
    }

    #[test]
    fn a_text_that_was_not_sent_waits_for_its_conversation() {
        let mut drafts = Drafts::default();
        drafts.keep("a".into(), "");
        assert_eq!(drafts.take("a"), "");
        // The user wrote on in the box, opened another issue, and then the first text came back.
        drafts.keep("a".into(), "And this?");
        drafts.keep("a".into(), "Why?");
        drafts.keep("b".into(), "Other");
        assert_eq!(drafts.take("a"), "Why?\n\nAnd this?");
        assert_eq!(drafts.take("a"), "", "it is in the box now");
        assert_eq!(drafts.take("b"), "Other");
    }
}
