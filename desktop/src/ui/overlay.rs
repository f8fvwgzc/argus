//! What lies over a page, and the buttons in it, in ONE set of sizes (DESIGN.md, "Sizes"). No
//! other file writes the width of a dialog or of a sheet, or the height of a button in one.
//!
//! | what | how it is made | size |
//! |---|---|---|
//! | a question with two buttons | [`Question`] | [`Width::Small`] |
//! | a dialog with a form | [`open`], its inside is [`inside`] with [`foot`] and [`button`] | [`Width::Form`] |
//! | a dialog with a list or a long text | the same | [`Width::Large`] |
//! | a sheet at the right edge | [`sheet`] | [`Side`] |
//! | a notice | [`Notice`], or `AppState::say` for the card under a page | [`theme::TOAST_WIDTH`] |
//! | a button | [`ButtonHeights`]: `.small()` in rows (`.dense()` in a table of small text), `.head()` in the head of a page, [`button`] in a dialog | 24, 28, 32 |
//!
//! Every dialog sits in the middle of the window; its buttons stand at the bottom right, Cancel
//! before the main one, 8 apart; Escape cancels. A button that deletes is red, says what it
//! deletes, and is never what Return presses ([`Question::deletes`]). What can be long scrolls
//! inside, between the title and the buttons ([`inside`]).
//!
//! A notice that goes by itself stays [`NOTICE_STAYS`] and has at most [`NOTICE_LINES`] lines; a
//! failure, a warning and whatever leaves something to do stay until they are closed
//! ([`goes_by_itself`]).

use std::rc::Rc;
use std::time::Duration;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    Anchor, AnyElement, App, Div, ElementId, Entity, FontWeight, InteractiveElement as _, IntoElement,
    ParentElement as _, Pixels, Render, SharedString, StatefulInteractiveElement as _, Styled as _, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::dialog::{Dialog, DialogEntrance, DialogFooter, DialogId};
use gpui_component::notification::Notification;
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::sheet::Sheet;
use gpui_component::{ActiveTheme as _, Edges, Sizable as _, Size, Theme, WindowExt as _, h_flex, v_flex};

use super::widgets::{self, Tone};
use crate::theme;

// ------------------------------------------------------------------------------------------
// Buttons
// ------------------------------------------------------------------------------------------

/// The three heights of a button: `.small()` (24, [`theme::BUTTON_SMALL`]) in rows, cards and
/// lists is the library's own; the other two are here. One radius for all: the library's
/// buttons take [`theme::RADIUS_BUTTON`] by themselves.
pub trait ButtonHeights {
    /// In a row of a table whose text is 12 px: as high as `.small()`, with the text of the
    /// table. The library's smallest button is 20 high, which is under the least for a click.
    fn dense(self) -> Self;
    /// [`dense`](Self::dense) for a button that is an icon only: 24 by 24, the icon stays 12.
    fn dense_icon(self) -> Self;
    /// In the head of a page: [`theme::BUTTON`] high.
    fn head(self) -> Self;
    /// In a dialog and at the foot of a sheet: [`theme::BUTTON_LARGE`] high.
    fn large_foot(self) -> Self;
}

impl ButtonHeights for Button {
    fn dense(self) -> Self {
        self.with_size(Size::XSmall).h(theme::BUTTON_SMALL)
    }

    fn dense_icon(self) -> Self {
        self.with_size(Size::XSmall).size(theme::BUTTON_SMALL)
    }

    fn head(self) -> Self {
        self.with_size(Size::Small).h(theme::BUTTON).px(theme::MD)
    }

    fn large_foot(self) -> Self {
        self.with_size(Size::Medium).h(theme::BUTTON_LARGE).px(theme::MD)
    }
}

/// A button of a dialog or of the foot of a sheet.
pub fn button(id: impl Into<ElementId>, label: impl Into<SharedString>) -> Button {
    Button::new(id).label(label).large_foot()
}

// ------------------------------------------------------------------------------------------
// Dialogs
// ------------------------------------------------------------------------------------------

/// The three widths of a dialog.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Width {
    /// A question with two buttons.
    Small,
    /// A form.
    Form,
    /// A list or a long text; the search too.
    Large,
}

impl Width {
    pub const fn px(self) -> Pixels {
        match self {
            Self::Small => theme::DIALOG_SMALL,
            Self::Form => theme::DIALOG,
            Self::Large => theme::DIALOG_LARGE,
        }
    }
}

/// A dialog is never taller than this, however tall the window is.
const DIALOG_MOST: f32 = 600.;
/// What the library keeps clear around a dialog, at each side.
const DIALOG_MARGIN: f32 = 16.;
/// What a dialog has around its scrolling part: its padding twice, the title, the row of
/// buttons, and the two gaps between them.
const DIALOG_CHROME: f32 = 2. * 16. + 20. + 8. + 16. + 32.;

/// How tall the scrolling part of a dialog may be in a window `window` tall.
fn body_most(window: f32) -> f32 {
    (DIALOG_MOST.min(window - 2. * DIALOG_MARGIN) - DIALOG_CHROME).max(120.)
}

/// The shape of every dialog: one of the three widths, in the middle of the window, fading in
/// where it stays. A click beside it does not close it: what was typed would be lost.
pub fn shape(dialog: Dialog, width: Width) -> Dialog {
    dialog
        .w(width.px())
        .centered()
        .entrance(DialogEntrance::FadeSlide)
        .overlay_closable(false)
}

/// Opens a dialog with `title` whose inside is `view` (a form: its `render` gives [`inside`]).
/// Escape and the close button close it; keep the id to close it after a save.
pub fn open<V: Render>(
    title: impl Into<SharedString>,
    width: Width,
    view: &Entity<V>,
    window: &mut Window,
    cx: &mut App,
) -> DialogId {
    let (title, view) = (title.into(), view.clone());
    window.open_dialog(cx, move |dialog, _, _| {
        let view = view.clone();
        shape(dialog, width)
            .title(title.clone())
            .content(move |content, _, _| content.child(view.clone()))
    })
}

/// The inside of a dialog: `body` over `foot`. The body scrolls when the window is too low for
/// it; the title and the buttons stay.
pub fn inside(body: impl IntoElement, foot: impl IntoElement, window: &Window) -> Div {
    let most = body_most(window.viewport_size().height.as_f32());
    v_flex()
        .w_full()
        .gap(theme::LG)
        .child(
            div()
                .max_h(px(most))
                .overflow_y_scrollbar()
                .child(v_flex().w_full().child(body)),
        )
        .child(foot)
}

/// The row of buttons at the foot of a dialog: at the right, [`theme::SM`] apart, Cancel before
/// the main one. What belongs at the left (a second way, a box to tick) comes first, then
/// [`gap`].
pub fn foot() -> Div {
    h_flex().w_full().flex_none().gap(theme::SM).justify_end()
}

/// Pushes what follows in a [`foot`] to the right.
pub fn gap() -> Div {
    div().flex_1()
}

/// The Cancel button of a form: "Close" while what was sent is on its way, as nothing is
/// cancelled any more. Add `on_click`.
pub fn cancel(id: impl Into<ElementId>, sent: bool) -> Button {
    button(id, if sent { "Close" } else { "Cancel" })
}

/// A question with two buttons, in the smallest dialog.
///
/// ```ignore
/// overlay::Question::new("Delete this issue?")
///     .text("Its worktree and its branch stay.")
///     .deletes("Delete issue")
///     .ask(window, cx, move |_, cx| { /* delete it */ });
/// ```
#[derive(Debug, Clone)]
pub struct Question {
    title: SharedString,
    text: SharedString,
    /// What it is about, under the text; `true`: a path, in the font of code.
    about: Option<(SharedString, bool)>,
    ok: SharedString,
    cancel: SharedString,
    deletes: bool,
}

impl Question {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self {
            title: title.into(),
            text: SharedString::default(),
            about: None,
            ok: "OK".into(),
            cancel: "Cancel".into(),
            deletes: false,
        }
    }

    /// What happens, and what does not, in a sentence or two.
    pub fn text(mut self, text: impl Into<SharedString>) -> Self {
        self.text = text.into();
        self
    }

    /// The name of what it is about, on a line of its own.
    pub fn about(mut self, name: impl Into<SharedString>) -> Self {
        self.about = Some((name.into(), false));
        self
    }

    /// The path of what it is about, on a line of its own.
    pub fn path(mut self, path: impl Into<SharedString>) -> Self {
        self.about = Some((path.into(), true));
        self
    }

    /// The main button, for something that can be done again or undone. Return presses it.
    pub fn ok(mut self, label: impl Into<SharedString>) -> Self {
        (self.ok, self.deletes) = (label.into(), false);
        self
    }

    /// The main button, for something that deletes or cannot be undone: red, and Return does
    /// not press it. `label` says what goes: "Delete issue", never "Delete" or "OK".
    pub fn deletes(mut self, label: impl Into<SharedString>) -> Self {
        (self.ok, self.deletes) = (label.into(), true);
        self
    }

    /// Another word for Cancel, for example "Keep".
    pub fn cancel(mut self, label: impl Into<SharedString>) -> Self {
        self.cancel = label.into();
        self
    }

    /// Whether Return presses the main button.
    pub fn return_confirms(&self) -> bool {
        !self.deletes
    }

    /// Asks. `then` runs once the main button is pressed, after the dialog is closed.
    pub fn ask(self, window: &mut Window, cx: &mut App, then: impl Fn(&mut Window, &mut App) + 'static) -> DialogId {
        let then = Rc::new(then);
        window.open_alert_dialog(cx, move |alert, _, cx| {
            let Self {
                title,
                text,
                about,
                ok,
                cancel,
                deletes,
            } = self.clone();
            let (by_return, by_click) = (then.clone(), then.clone());
            let main = button("question-ok", ok)
                .map(|button| if deletes { button.danger() } else { button.primary() })
                .on_click(move |_, window, cx| {
                    window.close_dialog(cx);
                    by_click(window, cx);
                });
            let cancel = button("question-cancel", cancel).on_click(|_, window, cx| window.close_dialog(cx));
            let mono = theme::mono(cx);
            let mut alert = alert
                .width(Width::Small.px())
                .centered()
                .entrance(DialogEntrance::FadeSlide)
                .title(title)
                .footer(DialogFooter::new().child(cancel).child(main))
                // Return: the main button, unless it deletes.
                .on_ok(move |_, window, cx| {
                    if !deletes {
                        by_return(window, cx);
                    }
                    !deletes
                });
            if !text.is_empty() {
                alert = alert.description(text);
            }
            if let Some((name, path)) = about {
                alert = alert.child(
                    div()
                        .min_w_0()
                        .when(path, |s| s.font_family(mono.clone()).text_size(theme::MONO))
                        .child(name),
                );
            }
            alert
        })
    }
}

// ------------------------------------------------------------------------------------------
// Sheets
// ------------------------------------------------------------------------------------------

/// The three widths of a sheet at the right edge.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// A few facts.
    Narrow,
    /// One thing to read and change.
    Standard,
    /// A long text: a conversation, a prompt.
    Wide,
}

impl Side {
    pub const fn px(self) -> Pixels {
        match self {
            Self::Narrow => theme::SHEET_NARROW,
            Self::Standard => theme::SHEET,
            Self::Wide => theme::SHEET_WIDE,
        }
    }
}

/// The shape of every sheet at the right edge: one of the three widths, and nothing over the
/// page behind it, which stays usable. Escape and the close button close it.
pub fn sheet(sheet: Sheet, width: Side, cx: &App) -> Sheet {
    sheet.size(width.px()).overlay(false).bg(theme::palette(cx).surface)
}

/// The title of a sheet: one line, cut with its whole text in a tooltip.
pub fn sheet_title(title: impl Into<SharedString>) -> impl IntoElement {
    let title: SharedString = title.into();
    div()
        .id("sheet-title")
        .min_w_0()
        .truncate()
        .text_size(theme::BODY)
        .font_weight(FontWeight::SEMIBOLD)
        .tooltip(widgets::wide_tip(title.clone()))
        .child(title)
}

// ------------------------------------------------------------------------------------------
// Notices
// ------------------------------------------------------------------------------------------

/// How long a notice stays that goes by itself.
pub const NOTICE_STAYS: Duration = Duration::from_secs(5);
/// The lines of a notice that goes by itself; the rest is in its tooltip.
pub const NOTICE_LINES: usize = 2;
/// The notices that are shown at once; an older one waits.
const NOTICES_MOST: usize = 3;

/// The rule of every notice: what went well or only tells something goes by itself; a failure
/// and a warning stay until they are closed.
pub fn goes_by_itself(tone: Tone) -> bool {
    matches!(tone, Tone::Ok | Tone::Dim | Tone::Neutral)
}

/// The words of a notice, as the card under a page and the library's notice both draw them: in
/// the colour of the tone, small; cut after [`NOTICE_LINES`] lines when it goes by itself, with
/// the whole text in a tooltip.
pub fn notice_words(
    id: impl Into<ElementId>,
    title: Option<SharedString>,
    text: SharedString,
    tone: Tone,
    goes: bool,
    cx: &App,
) -> AnyElement {
    let p = theme::palette(cx);
    let whole = match &title {
        Some(title) => SharedString::from(format!("{title}\n{text}")),
        None => text.clone(),
    };
    v_flex()
        .id(id)
        .flex_1()
        .min_w_0()
        .text_size(theme::CAPTION)
        .text_color(tone.color(&p))
        .children(title.map(|title| div().font_weight(FontWeight::MEDIUM).truncate().child(title)))
        .child(
            div()
                .w_full()
                .when(goes, |s| s.line_clamp(NOTICE_LINES).text_ellipsis())
                .child(text),
        )
        .when(goes, |s| s.tooltip(widgets::wide_tip(whole)))
        .into_any_element()
}

/// A notice over the page, for a page that has no `AppState` at hand or tells more than one
/// thing at a time (the pages of Settings and of the Dashboard). It follows the same rule and
/// has the same look as the card `AppState::say` shows under a page.
#[derive(Debug, Clone, PartialEq)]
pub struct Notice {
    title: Option<SharedString>,
    text: SharedString,
    tone: Tone,
    stays: bool,
}

impl Notice {
    pub fn new(text: impl Into<SharedString>, tone: Tone) -> Self {
        Self {
            title: None,
            text: text.into(),
            tone,
            stays: !goes_by_itself(tone),
        }
    }

    /// Something went well.
    pub fn ok(text: impl Into<SharedString>) -> Self {
        Self::new(text, Tone::Ok)
    }

    /// Something to know.
    pub fn told(text: impl Into<SharedString>) -> Self {
        Self::new(text, Tone::Neutral)
    }

    /// Something works, but not as it should.
    pub fn warned(text: impl Into<SharedString>) -> Self {
        Self::new(text, Tone::Warn)
    }

    /// Something failed: it stays until it is closed.
    pub fn failed(text: impl Into<SharedString>) -> Self {
        Self::new(text, Tone::Bad)
    }

    /// What failed, in a line over why.
    pub fn title(mut self, title: impl Into<SharedString>) -> Self {
        self.title = Some(title.into());
        self
    }

    /// It leaves something for the user to do: it stays until it is closed, whatever its tone.
    pub fn stays(mut self, stays: bool) -> Self {
        self.stays = stays || !goes_by_itself(self.tone);
        self
    }

    /// Whether it goes by itself after [`NOTICE_STAYS`].
    pub fn goes(&self) -> bool {
        !self.stays
    }

    /// Shows it in `window`.
    pub fn show(self, window: &mut Window, cx: &mut App) {
        seat_notices(None, cx);
        let goes = self.goes();
        let Self { title, text, tone, .. } = self;
        let p = theme::palette(cx);
        let note = Notification::new()
            .autohide(goes)
            .px(theme::LG)
            .py(theme::SM)
            // The ground and the line of the card under a page.
            .bg(p.surface)
            .border_color(p.hairline)
            .content(move |_, _, cx| notice_words("notice-words", title.clone(), text.clone(), tone, goes, cx));
        window.push_notification(note, cx);
    }
}

/// Where the content of the window is: what the notices stand in the middle of.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Seat {
    /// The left edge of the content: after the rail, the sidebar and the list.
    pub left: Pixels,
    /// How wide the content is.
    pub width: Pixels,
    /// How high the card of `AppState::say` is while it shows, else nothing: the library's
    /// notices stand over it and never on it.
    pub over: Pixels,
}

/// Where the library's notices stand: at the bottom, in the middle of the content, where the
/// card of `AppState::say` is too, and over that card while it shows; `None` keeps the place.
/// The window calls this when it draws; [`Notice::show`] calls it so that the width and the
/// number hold in every window.
pub fn seat_notices(seat: Option<Seat>, cx: &mut App) {
    let now = &cx.theme().notification;
    let placed = now.placement == Anchor::BottomLeft;
    let (left, bottom) = match seat {
        Some(seat) => (
            seat.left + ((seat.width - theme::TOAST_WIDTH) / 2.).max(Pixels::ZERO),
            theme::MD + seat.over,
        ),
        None if placed => (now.margins.left, now.margins.bottom),
        None => (theme::LG, theme::MD),
    };
    let margins = Edges {
        left,
        bottom,
        ..now.margins
    };
    let same = placed && now.margins == margins && now.width == theme::TOAST_WIDTH && now.max_items == NOTICES_MOST;
    if same {
        return;
    }
    let settings = &mut Theme::global_mut(cx).notification;
    settings.placement = Anchor::BottomLeft;
    settings.margins = margins;
    settings.width = theme::TOAST_WIDTH;
    settings.max_items = NOTICES_MOST;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_dialog_and_sheet_takes_one_of_the_three_widths() {
        assert_eq!(
            [Width::Small, Width::Form, Width::Large].map(|w| w.px().as_f32()),
            [360., 480., 640.]
        );
        assert_eq!(
            [Side::Narrow, Side::Standard, Side::Wide].map(|w| w.px().as_f32()),
            [320., 480., 640.]
        );
        // The widest of them fits the smallest window with the library's margin at both sides.
        assert!(Width::Large.px().as_f32() + 2. * DIALOG_MARGIN <= theme::WINDOW_MIN.0);
    }

    #[test]
    fn a_dialog_fits_the_smallest_window_and_does_not_grow_with_a_tall_one() {
        let whole = |window: f32| body_most(window) + DIALOG_CHROME;
        assert!(whole(theme::WINDOW_MIN.1) <= theme::WINDOW_MIN.1 - 2. * DIALOG_MARGIN);
        assert_eq!(whole(2000.), DIALOG_MOST);
        // A window lower than any the app opens still shows some of the body.
        assert_eq!(body_most(100.), 120.);
    }

    #[test]
    fn a_button_that_deletes_is_never_what_return_presses() {
        let rename = Question::new("Re-enable the rule?").ok("Re-enable");
        assert!(rename.return_confirms());
        let delete = Question::new("Delete this issue?").deletes("Delete issue");
        assert!(!delete.return_confirms());
        assert_eq!(delete.ok, "Delete issue");
        // The last word counts.
        assert!(delete.ok("Keep").return_confirms());
    }

    #[test]
    fn only_what_went_well_goes_by_itself() {
        for tone in [Tone::Ok, Tone::Dim, Tone::Neutral] {
            assert!(goes_by_itself(tone));
            assert!(Notice::new("Saved.", tone).goes());
            assert!(!Notice::new("Restart Codex to use it.", tone).stays(true).goes());
        }
        for tone in [Tone::Warn, Tone::Bad] {
            assert!(!goes_by_itself(tone));
            assert!(!Notice::new("It failed.", tone).goes());
            // A failure cannot be made to go.
            assert!(!Notice::new("It failed.", tone).stays(false).goes());
        }
        assert_eq!(NOTICE_STAYS, Duration::from_secs(5));
    }
}
