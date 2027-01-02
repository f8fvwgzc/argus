//! Palette, type scale, spacing and light/dark handling (DESIGN.md section 2, "Design system").
//!
//! Sizes and spacing follow Wake (<https://github.com/iAmCorey/Wake>, MIT, see
//! `THIRD_PARTY_NOTICES.md`). The colours are Argus' own: grey and navy. In light the
//! rail, the sidebar and the page are white and a slim light line divides them; only what lies in
//! a page (a column of the board, a chosen row, a quiet button) has a very light grey. Navy is the main button (a light navy in the
//! dark), links, the running dot, the chosen tab and progress. Soft gradients ([`gradient`]) and
//! eight named colours for the statuses of a board ([`StatusColor`]), each as a dot, as a step
//! that is read as text and as a soft tint. The gpui-component theme is overwritten with the same
//! palette so its buttons, tables, tabs and menus match. Light is the default; a choice in
//! Settings also sets `NSApp.appearance`, so the traffic lights and native menus agree with the
//! colours.
//!
//! Views read colours with [`palette`] and copy them into locals before building listeners.

use std::sync::Arc;
use std::time::Duration;

use gpui::{
    Animation, AnimationExt as _, AnyElement, App, Background, ColorSpace, ElementId, FontFeatures, Global, Hsla,
    IntoElement, Pixels, SharedString, Styled, WindowAppearance, ease_out_quint, linear_color_stop, linear_gradient,
    px, rgba,
};
use gpui_component::scroll::ScrollbarMode;
use gpui_component::{Theme, ThemeMode};
use serde::{Deserialize, Serialize};

/// SF Pro.
pub const FONT: &str = ".SystemUIFont";
/// Used when SF Mono is not installed as a named family.
pub const FALLBACK_MONO: &str = "Menlo";

// Type: five steps, and three for conversations.

/// Page titles, titles of what is read, big numbers (semibold).
pub const TITLE: Pixels = px(22.);
/// The sidebar's title, dialog titles, supporting numbers (semibold).
pub const HEADING: Pixels = px(16.);
/// Rows, list titles (medium), buttons, inputs.
pub const BODY: Pixels = px(14.);
/// Explanations, sub rows, table cells.
pub const CAPTION: Pixels = px(12.);
/// Metadata, counts, group heads, axes.
pub const LABEL: Pixels = px(11.);
/// SF Mono for paths, ids and code.
pub const MONO: Pixels = px(12.);
/// The user's words in a conversation.
pub const MESSAGE_USER: Pixels = px(13.5);
/// The agent's words.
pub const MESSAGE: Pixels = px(13.);

// Spacing: a 4 px grid, and the one gap between an icon and its text.

pub const XS: Pixels = px(4.);
pub const SM: Pixels = px(8.);
pub const MD: Pixels = px(12.);
pub const LG: Pixels = px(16.);
pub const XL: Pixels = px(20.);
pub const XXL: Pixels = px(24.);
/// Between an icon and the text after it, everywhere.
pub const ICON_GAP: Pixels = px(6.);

/// Panels, dialogs, cards, the columns of a board.
pub const RADIUS_CARD: Pixels = px(14.);
/// Rows, boxes inside a page, the buttons of the rail.
pub const RADIUS_ROW: Pixels = px(9.);
/// Buttons and inputs: the library's controls take this one.
pub const RADIUS_BUTTON: Pixels = px(8.);
/// Badges.
pub const RADIUS_BADGE: Pixels = px(6.);
/// A card in a column of the board: between a row and the column around it.
pub const RADIUS_BOARD_CARD: Pixels = px(10.);
/// A column of the board.
pub const RADIUS_COLUMN: Pixels = px(12.);

/// The one height of a chip: a badge, a pill, a filter that is on or off. Its radius is
/// [`RADIUS_BADGE`].
pub const CHIP: Pixels = px(22.);
/// The one size of a dot that says a state or a status.
pub const DOT: Pixels = px(6.);

// Widths. The numbers a `const fn` needs are kept as plain numbers next to their `Pixels`.

const RAIL: f32 = 48.;
const SIDEBAR: f32 = 240.;
const PAGE_SIDE: f32 = 24.;

/// The one height of every bar: the strips at the top of the window, a row of tabs, the tools
/// over a page, the head of a list and of a column, and a foot. The rail is as wide, and its
/// places are as high, so all of them stand on the same lines.
pub const TITLEBAR: Pixels = px(48.);
/// The rail of icons at the left edge of the window.
pub const RAIL_WIDTH: Pixels = px(RAIL);
/// The sidebar next to the rail.
pub const SIDEBAR_WIDTH: Pixels = px(SIDEBAR);
/// The list column.
pub const LIST_WIDTH: Pixels = px(320.);
/// Widest text column.
pub const READING_WIDTH: Pixels = px(720.);
/// A window narrower than this has no room for the list column beside what is open: the list
/// gives way by itself, and ⌘\ brings it back.
pub const LIST_GIVES_WAY: f32 = 1200.;
/// The smallest main window: width, height.
pub const WINDOW_MIN: (f32, f32) = (1080., 640.);
/// The main window when it opens for the first time: width, height.
pub const WINDOW_DEFAULT: (f32, f32) = (1360., 840.);

/// Width of a full page in a window `window` wide: what the rail, the sidebar and the page's own
/// two sides ([`XXL`] each) leave. A page next to the list column has [`LIST_WIDTH`] less.
pub const fn page_width(window: f32) -> f32 {
    window - RAIL - SIDEBAR - 2. * PAGE_SIDE
}

/// The page in the smallest window: no table and no row of numbers may be wider.
pub const PAGE_MIN: f32 = page_width(WINDOW_MIN.0);

// Motion: three lengths, the same the library's own controls use.

/// A control answers: a hover that fades, a mark that appears.
pub const MOTION_FAST: Duration = Duration::from_millis(120);
/// A place comes in.
pub const MOTION: Duration = Duration::from_millis(180);
/// A panel slides.
pub const MOTION_SLOW: Duration = Duration::from_millis(280);

/// Fades `element` in, once per `id`: make the id from the place that is shown, never from
/// something a poll changes, or it plays again with every answer. With "Reduce motion" set in
/// the system it is shown at once.
pub fn enter(id: impl Into<ElementId>, element: impl IntoElement + Styled + 'static) -> AnyElement {
    element
        .with_animation(
            id,
            Animation::new(MOTION).with_easing(ease_out_quint()),
            |element, t| element.opacity(t),
        )
        .into_any_element()
}

/// How long the floating panel of an issue takes to slide in.
pub const MOTION_SPRING: Duration = Duration::from_millis(420);

/// The way of a spring that is let go: fast at first, a little past its place, then at rest.
/// 0 at the start and 1 at the end; the most it goes past is about a tenth.
pub fn spring() -> impl Fn(f32) -> f32 {
    |t| {
        if t >= 1. {
            return 1.;
        }
        1. - (-6.5 * t).exp() * (8. * t).cos()
    }
}

// Sizes of what lies over a page, and of buttons (DESIGN.md, "Sizes"): one set for every page.

/// A dialog that asks one question and has two buttons.
pub const DIALOG_SMALL: Pixels = px(360.);
/// A dialog with a form.
pub const DIALOG: Pixels = px(480.);
/// A dialog with a list or a long text.
pub const DIALOG_LARGE: Pixels = px(640.);
/// A sheet at the right edge with a few facts.
pub const SHEET_NARROW: Pixels = px(320.);
/// A sheet at the right edge with one thing to read and change: a task of a plan.
pub const SHEET: Pixels = px(480.);
/// A sheet at the right edge with a long text: a conversation, a prompt.
pub const SHEET_WIDE: Pixels = px(640.);
/// A notice that goes by itself.
pub const TOAST_WIDTH: Pixels = px(320.);
/// A button in a row, a card or a list.
pub const BUTTON_SMALL: Pixels = px(24.);
/// A button in the head of a page.
pub const BUTTON: Pixels = px(28.);
/// A button in a dialog or at the foot of a sheet.
pub const BUTTON_LARGE: Pixels = px(32.);

/// What lies over a page comes in: a sheet, a notice, the panel of an issue.
pub const MOTION_IN: Duration = Duration::from_millis(240);
/// ... and leaves, faster than it came.
pub const MOTION_OUT: Duration = Duration::from_millis(150);
/// A large part of a page moves to another place: an approved plan goes up into the head.
pub const MOTION_MOVE: Duration = Duration::from_millis(400);

/// The curve of a cubic Bezier line from (0, 0) to (1, 1) with the handles (x1, y1) and (x2, y2),
/// as a function of time: 0 at 0 and 1 at 1.
fn bezier(x1: f32, y1: f32, x2: f32, y2: f32) -> impl Fn(f32) -> f32 {
    let at = |a: f32, b: f32, s: f32| {
        let r = 1. - s;
        3. * r * r * s * a + 3. * r * s * s * b + s * s * s
    };
    move |t| {
        if t <= 0. {
            return 0.;
        }
        if t >= 1. {
            return 1.;
        }
        // x(s) grows with s: halve the range until x(s) is t.
        let (mut low, mut high) = (0_f32, 1_f32);
        for _ in 0..24 {
            let s = (low + high) / 2.;
            if at(x1, x2, s) < t {
                low = s;
            } else {
                high = s;
            }
        }
        at(y1, y2, (low + high) / 2.)
    }
}

/// The way of something that comes in: fast at first, slower at its place.
pub fn ease_enter() -> impl Fn(f32) -> f32 {
    bezier(0., 0., 0.38, 0.9)
}

/// The way of something that leaves: slow at first, then fast.
pub fn ease_leave() -> impl Fn(f32) -> f32 {
    bezier(0.2, 0., 1., 0.9)
}

/// The way of something that moves from one place to another and stays in view.
pub fn ease_move() -> impl Fn(f32) -> f32 {
    bezier(0.2, 0., 0.38, 0.9)
}

/// A soft ground of two colours, for example `gradient(180., p.page_grad)`: `angle` in degrees as
/// in CSS (180 runs from the top to the bottom, 90 from the left to the right). Only an element
/// of our own takes it with `.bg(…)`; the library's controls take plain colours.
pub fn gradient(angle: f32, stops: [Hsla; 2]) -> Background {
    linear_gradient(angle, linear_color_stop(stops[0], 0.), linear_color_stop(stops[1], 1.))
        .color_space(ColorSpace::Oklab)
}

/// The colour of a status of the board. A status stores the name, never a colour value, so both
/// modes and the contrast test keep working.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum StatusColor {
    #[default]
    Grey,
    Navy,
    Blue,
    Teal,
    Green,
    Amber,
    Red,
    Violet,
}

impl StatusColor {
    /// In the order of [`Palette::status`].
    pub const ALL: [Self; 8] = [
        Self::Grey,
        Self::Navy,
        Self::Blue,
        Self::Teal,
        Self::Green,
        Self::Amber,
        Self::Red,
        Self::Violet,
    ];

    /// The name the engine stores.
    pub fn name(self) -> &'static str {
        match self {
            Self::Grey => "grey",
            Self::Navy => "navy",
            Self::Blue => "blue",
            Self::Teal => "teal",
            Self::Green => "green",
            Self::Amber => "amber",
            Self::Red => "red",
            Self::Violet => "violet",
        }
    }

    /// The colour of a stored name; `None` for a name this version does not know.
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|color| color.name() == name)
    }
}

/// One status colour in its three steps ([`Palette::status_tone`]).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StatusTone {
    /// Seen and not read: the dot of a chip, of a column, of a row.
    pub dot: Hsla,
    /// Read: the words of a chip, the number in the count box of a column.
    pub text: Hsla,
    /// The ground of the count box of a column; see-through, it lies on the column.
    pub soft: Hsla,
}

/// The user's appearance choice (Settings > Appearance).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    /// Follow the OS.
    System,
    #[default]
    Light,
    Dark,
}

impl Appearance {
    /// Label for the Settings control.
    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
        }
    }

    /// Whether this choice shows dark; `system_dark`: macOS is dark now.
    pub fn is_dark(self, system_dark: bool) -> bool {
        match self {
            Self::Light => false,
            Self::Dark => true,
            Self::System => system_dark,
        }
    }

    /// The choice the rail's button makes: the opposite of what shows now. A choice that
    /// follows macOS becomes a fixed one, the opposite of what macOS shows.
    pub fn switched(self, system_dark: bool) -> Self {
        if self.is_dark(system_dark) {
            Self::Light
        } else {
            Self::Dark
        }
    }
}

/// Resolved colours for the current mode. `Copy`: take it by value into closures.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub dark: bool,
    /// Full pages and the header over what is read.
    pub window: Hsla,
    /// What is read: transcripts, cards, tables; menus and dialogs too.
    pub surface: Hsla,
    pub sidebar: Hsla,
    pub sidebar_ink: Hsla,
    pub sidebar_line: Hsla,
    /// Selected row of the sidebar; hovered at 55%.
    pub sidebar_active: Hsla,
    pub sidebar_active_ink: Hsla,
    /// The list column.
    pub list: Hsla,
    pub list_hover: Hsla,
    /// Selected rows outside the sidebar.
    pub list_active: Hsla,
    /// 1 px lines.
    pub hairline: Hsla,
    /// Borders of inputs and composers.
    pub line_strong: Hsla,
    /// Badges, the user's bubble, icon circles, empty tracks.
    pub muted: Hsla,
    /// Hovered rows on any surface.
    pub hover: Hsla,
    /// Quiet buttons and the search field.
    pub fill: Hsla,
    pub fill_hover: Hsla,
    pub fill_active: Hsla,
    pub ink: Hsla,
    /// Everything that is not the main text.
    pub dim: Hsla,
    pub accent: Hsla,
    pub accent_hover: Hsla,
    pub accent_active: Hsla,
    pub accent_soft: Hsla,
    /// Text on an accent background.
    pub on_accent: Hsla,
    /// The main button: navy with white text, and the light navy with dark text in the dark.
    /// The accent and its steps.
    pub primary: Hsla,
    pub primary_hover: Hsla,
    pub primary_active: Hsla,
    /// Text on the main button.
    pub on_primary: Hsla,
    /// Ground of the rail.
    pub rail: Hsla,
    /// An icon at rest: in the rail, next to a row. Not for text.
    pub icon: Hsla,
    /// The header strip of the content, from its top to its line.
    pub page_grad: [Hsla; 2],
    /// The pale ground of a column of the board, at its head.
    pub column: Hsla,
    /// The same from its head to its foot.
    pub board_grad: [Hsla; 2],
    /// Progress bars and the mark of the chosen status; `on_accent` is read on it.
    pub navy_grad: [Hsla; 2],
    /// The colours a status of the board can have, in the order of [`StatusColor::ALL`]: each is
    /// seen as a small dot on a page, a card and a column.
    pub status: [Hsla; 8],
    /// The same colours as a step that is read: the words of a chip, the number in the count box
    /// of a column. At least 4.5 on a page, a card, a column and on its own soft tint.
    pub status_text: [Hsla; 8],
    /// The same colours as a soft tint: the count box of a column.
    pub status_soft: [Hsla; 8],
    /// Exit code 0, added lines, finished work.
    pub success: Hsla,
    /// "Needs you".
    pub warn: Hsla,
    pub bad: Hsla,
    /// Outline of the model badge.
    pub model: Hsla,
    /// Lane colours of the branch graph, cycled by lane.
    pub lanes: [Hsla; 6],
    /// Token mix: cached input, fresh input, output, reasoning.
    pub mix: [Hsla; 4],
}

fn hex(rgb: u32, alpha: f32) -> Hsla {
    let a = (alpha.clamp(0., 1.) * 255.).round() as u32;
    rgba((rgb << 8) | a).into()
}

/// The eight colours of a status, in the order of [`StatusColor::ALL`]: as a dot.
const LIGHT_STATUS: [u32; 8] = [
    0x7d8390, 0x1f3a6e, 0x3366f0, 0x0f8f94, 0x18794e, 0xb87503, 0xc62a32, 0x8b4fd0,
];
const DARK_STATUS: [u32; 8] = [
    0x8b92a0, 0x8296c4, 0x4c8dff, 0x2db6c8, 0x56c789, 0xd9a741, 0xff7a70, 0xb58cf0,
];
/// The ground of a column of the board.
const LIGHT_COLUMN: u32 = 0xf6f6f9;
/// ... and where it ends at its foot, in light: it grows brighter on the way.
const LIGHT_COLUMN_END: u32 = 0xfafafc;
const DARK_COLUMN: u32 = 0x0d0f13;

/// Lane colours, the same in both modes.
const SERIES: [u32; 6] = [0x7a8dff, 0x2db6c8, 0xc98a2e, 0x3aae8c, 0xb05ce6, 0xe4739e];

impl Palette {
    /// Dark palette: the light one's hue, each step towards the reading area a little lighter.
    pub fn dark() -> Self {
        let accent = 0x8aa6e6;
        Self {
            dark: true,
            window: hex(0x111318, 1.),
            surface: hex(0x171a21, 1.),
            sidebar: hex(0x0f1116, 1.),
            sidebar_ink: hex(0xc6cad3, 1.),
            sidebar_line: hex(0x20232b, 1.),
            sidebar_active: hex(0x1e222b, 1.),
            sidebar_active_ink: hex(0xf3f4f7, 1.),
            list: hex(0x0f1115, 1.),
            list_hover: hex(0x1a1d24, 1.),
            list_active: hex(0x1c2740, 1.),
            hairline: hex(0x262931, 1.),
            line_strong: hex(0x353945, 1.),
            muted: hex(0x20232b, 1.),
            hover: hex(0xffffff, 0.04),
            fill: hex(0x1f222a, 1.),
            fill_hover: hex(0x292d37, 1.),
            fill_active: hex(0x333845, 1.),
            ink: hex(0xeceef2, 1.),
            dim: hex(0xa0a6b4, 1.),
            // Navy that is read as text on a dark page is a light blue.
            accent: hex(accent, 1.),
            accent_hover: hex(0x9db5ec, 1.),
            accent_active: hex(0x7794d8, 1.),
            accent_soft: hex(accent, 0.16),
            on_accent: hex(0x0b1020, 1.),
            // The main button is the accent, step for step.
            primary: hex(accent, 1.),
            primary_hover: hex(0x9db5ec, 1.),
            primary_active: hex(0x7794d8, 1.),
            on_primary: hex(0x0b1020, 1.),
            rail: hex(0x0f1116, 1.),
            icon: hex(0x6e7583, 1.),
            page_grad: [hex(0x151922, 1.), hex(0x11141a, 1.)],
            column: hex(DARK_COLUMN, 1.),
            board_grad: [hex(DARK_COLUMN, 1.); 2],
            // Not a dark navy: on a dark page that would not be seen.
            navy_grad: [hex(accent, 1.), hex(0x5f7cc6, 1.)],
            status: DARK_STATUS.map(|c| hex(c, 1.)),
            status_text: [
                0xa3a9b6, 0x9db0dc, 0x7aa9ff, 0x4cc6d6, 0x6fd29b, 0xe0b455, 0xff8f86, 0xc3a1f4,
            ]
            .map(|c| hex(c, 1.)),
            status_soft: DARK_STATUS.map(|c| hex(c, 0.18)),
            success: hex(0x56c789, 1.),
            warn: hex(0xd9a741, 1.),
            bad: hex(0xff7a70, 1.),
            model: hex(0xd97757, 1.),
            lanes: SERIES.map(|c| hex(c, 1.)),
            mix: [0x5b86f7, 0x1ba3a8, 0xc9821f, 0xa45ad6].map(|c| hex(c, 1.)),
        }
    }

    /// Light palette: everything is white, and the few greys of one cool hue stay close to it.
    pub fn light() -> Self {
        let (accent, ink) = (0x1f3a6e, 0x17181b);
        Self {
            dark: false,
            window: hex(0xffffff, 1.),
            surface: hex(0xffffff, 1.),
            sidebar: hex(0xffffff, 1.),
            sidebar_ink: hex(0x3c3d42, 1.),
            sidebar_line: hex(0xe7e7eb, 1.),
            sidebar_active: hex(0xefeff1, 1.),
            sidebar_active_ink: hex(ink, 1.),
            list: hex(0xffffff, 1.),
            list_hover: hex(0xf6f6f8, 1.),
            list_active: hex(0xefeff1, 1.),
            hairline: hex(0xe7e7eb, 1.),
            line_strong: hex(0xd6d6db, 1.),
            muted: hex(0xf2f2f5, 1.),
            hover: hex(ink, 0.032),
            fill: hex(0xf2f2f5, 1.),
            fill_hover: hex(0xeaeaee, 1.),
            fill_active: hex(0xdddde2, 1.),
            ink: hex(ink, 1.),
            dim: hex(0x5f6067, 1.),
            accent: hex(accent, 1.),
            accent_hover: hex(0x2a4a88, 1.),
            accent_active: hex(0x172d57, 1.),
            accent_soft: hex(accent, 0.09),
            on_accent: hex(0xffffff, 1.),
            // The main button is the accent, step for step.
            primary: hex(accent, 1.),
            primary_hover: hex(0x2a4a88, 1.),
            primary_active: hex(0x172d57, 1.),
            on_primary: hex(0xffffff, 1.),
            rail: hex(0xffffff, 1.),
            icon: hex(0x7b7c84, 1.),
            page_grad: [hex(0xffffff, 1.), hex(0xffffff, 1.)],
            column: hex(LIGHT_COLUMN, 1.),
            board_grad: [hex(LIGHT_COLUMN, 1.), hex(LIGHT_COLUMN_END, 1.)],
            navy_grad: [hex(0x243760, 1.), hex(0x10151f, 1.)],
            status: LIGHT_STATUS.map(|c| hex(c, 1.)),
            status_text: [
                0x596070, 0x1f3a6e, 0x2553d4, 0x0a6c70, 0x146c45, 0x8a5200, 0xb4232b, 0x7440b8,
            ]
            .map(|c| hex(c, 1.)),
            status_soft: LIGHT_STATUS.map(|c| hex(c, 0.14)),
            success: hex(0x18794e, 1.),
            warn: hex(0x9a5b00, 1.),
            bad: hex(0xc62a32, 1.),
            model: hex(0xb4532f, 1.),
            lanes: SERIES.map(|c| hex(c, 1.)),
            // The token mix keeps its own blue: the dashboard's charts are as they were.
            mix: [0x3366f0, 0x1ba3a8, 0xd98a1f, 0xa45ad6].map(|c| hex(c, 1.)),
        }
    }

    /// `ink` at another opacity.
    pub fn ink_alpha(&self, alpha: f32) -> Hsla {
        Hsla { a: alpha, ..self.ink }
    }

    /// The colour of a status.
    pub fn status_color(&self, color: StatusColor) -> Hsla {
        self.status[color as usize]
    }

    /// The colour of a status by the name the engine stores; grey for a name not known here.
    pub fn status_named(&self, name: &str) -> Hsla {
        self.status_color(StatusColor::from_name(name).unwrap_or_default())
    }

    /// The three steps of a status colour: its dot, its text and its soft tint.
    pub fn status_tone(&self, color: StatusColor) -> StatusTone {
        let at = color as usize;
        StatusTone {
            dot: self.status[at],
            text: self.status_text[at],
            soft: self.status_soft[at],
        }
    }

    /// The three steps of a status colour by the name the engine stores; grey for a name not
    /// known here.
    pub fn status_tone_named(&self, name: &str) -> StatusTone {
        self.status_tone(StatusColor::from_name(name).unwrap_or_default())
    }
}

struct ThemeState {
    appearance: Appearance,
    palette: Palette,
    mono: SharedString,
    /// The mode last pushed into the gpui-component theme (`Some(true)` = dark).
    applied: Option<bool>,
}

impl Global for ThemeState {}

/// The current palette (light until [`init`] ran).
pub fn palette(cx: &App) -> Palette {
    cx.try_global::<ThemeState>()
        .map_or_else(Palette::light, |state| state.palette)
}

/// The monospace family in use (SF Mono when installed by name, else Menlo).
pub fn mono(cx: &App) -> SharedString {
    cx.try_global::<ThemeState>()
        .map_or_else(|| FALLBACK_MONO.into(), |state| state.mono.clone())
}

/// The saved appearance choice.
pub fn appearance(cx: &App) -> Appearance {
    cx.try_global::<ThemeState>()
        .map_or(Appearance::default(), |state| state.appearance)
}

/// `tnum`: tabular figures for numbers that update in place.
pub fn tabular() -> FontFeatures {
    FontFeatures(Arc::new(vec![("tnum".into(), 1)]))
}

/// Installs the palette. Call after `gpui_component::init` and before opening windows.
pub fn init(appearance: Appearance, cx: &mut App) {
    let mono: SharedString = if cx.text_system().all_font_names().iter().any(|name| name == "SF Mono") {
        "SF Mono".into()
    } else {
        FALLBACK_MONO.into()
    };
    cx.set_global(ThemeState {
        appearance,
        palette: Palette::light(),
        mono,
        applied: None,
    });
    set_native_appearance(appearance);
    sync(cx);
}

/// Changes the appearance choice and repaints every window.
pub fn set_appearance(appearance: Appearance, cx: &mut App) {
    if cx.has_global::<ThemeState>() {
        let state = cx.global_mut::<ThemeState>();
        state.appearance = appearance;
        state.applied = None;
    }
    set_native_appearance(appearance);
    sync(cx);
}

/// macOS shows dark now.
pub fn system_is_dark(cx: &App) -> bool {
    matches!(
        cx.window_appearance(),
        WindowAppearance::Dark | WindowAppearance::VibrantDark
    )
}

/// The app shows dark now: the saved choice, or macOS when the choice follows it.
pub fn is_dark(cx: &App) -> bool {
    appearance(cx).is_dark(system_is_dark(cx))
}

/// Re-reads the OS appearance and reapplies the palette if the mode changed. Called from the
/// windows' appearance observers.
pub fn sync(cx: &mut App) {
    let choice = appearance(cx);
    let dark = choice.is_dark(system_is_dark(cx));
    if cx
        .try_global::<ThemeState>()
        .is_some_and(|state| state.applied == Some(dark))
    {
        return;
    }
    let palette = if dark { Palette::dark() } else { Palette::light() };
    let mono = mono(cx);
    if cx.has_global::<ThemeState>() {
        let state = cx.global_mut::<ThemeState>();
        state.palette = palette;
        state.applied = Some(dark);
    }
    // `change` reloads the registered theme for the mode; edit colours in a second update.
    Theme::change(if dark { ThemeMode::Dark } else { ThemeMode::Light }, None, cx);
    Theme::update(cx, |theme| apply_palette(theme, &palette, mono));
}

/// Everything Argus sets on the library's theme is set here: `Theme::change` loads the library's
/// own theme again with every switch between light and dark, and this runs after it.
fn apply_palette(theme: &mut Theme, p: &Palette, mono: SharedString) {
    let clear = Hsla::transparent_black();
    let white = hex(0xffffff, 1.);

    theme.font_family = FONT.into();
    theme.font_size = BODY;
    theme.mono_font_family = mono;
    theme.mono_font_size = MESSAGE;
    theme.radius = RADIUS_BUTTON;
    theme.radius_lg = RADIUS_CARD;
    theme.shadow = true;
    theme.motion.duration_fast = MOTION_FAST;
    theme.motion.duration_normal = MOTION;
    theme.motion.duration_slow = MOTION_SLOW;
    // Focus only colours the border: a ring around the box is cut off by every rounded parent.
    theme.focus_ring = false;
    // A scroll bar shows while its content moves, and not at rest.
    theme.scrollbar_mode = ScrollbarMode::Scrolling;
    // A sheet begins under the line of the page's head and does not lie on it.
    theme.sheet.margin_top = TITLEBAR;

    let c = &mut theme.colors;
    c.background = p.window;
    c.foreground = p.ink;
    c.muted = p.muted;
    c.muted_foreground = p.dim;
    c.border = p.hairline;
    c.input = p.line_strong;
    c.ring = p.accent;
    c.caret = p.accent;
    c.selection = Hsla {
        a: if p.dark { 0.32 } else { 0.22 },
        ..p.accent
    };
    c.accent = p.fill_hover;
    c.accent_foreground = p.sidebar_active_ink;
    c.link = p.accent;
    c.link_hover = p.accent_hover;
    c.link_active = p.accent_active;
    c.overlay = hex(0x000000, if p.dark { 0.45 } else { 0.25 });
    c.window_border = p.hairline;
    c.popover = p.surface;
    c.popover_foreground = p.ink;
    c.group_box = p.surface;
    c.group_box_foreground = p.ink;
    c.description_list_label = p.muted;
    c.description_list_label_foreground = p.dim;
    c.skeleton = p.ink_alpha(0.07);
    c.progress_bar = p.accent;
    c.slider_bar = p.accent;
    c.slider_thumb = white;
    // A switch that is on has the main button's colour, navy, so its knob has the colour of the
    // text on that button; in the dark the track of one that is off is a grey the dark knob is
    // seen on.
    c.switch = if p.dark { hex(0x4a4f5c, 1.) } else { p.ink_alpha(0.18) };
    c.switch_thumb = p.on_primary;
    c.scrollbar = clear;
    c.scrollbar_thumb = hex(if p.dark { 0x353945 } else { 0xd3d6dd }, 1.);
    c.scrollbar_thumb_hover = hex(if p.dark { 0x474c5a } else { 0xb9bdc7 }, 1.);
    c.drag_border = p.accent;
    c.drop_target = p.accent_soft;

    // The main button, navy, and what the library colours like it: a ticked box, a switch that
    // is on.
    c.primary = p.primary;
    c.primary_hover = p.primary_hover;
    c.primary_active = p.primary_active;
    c.primary_foreground = p.on_primary;
    c.secondary = p.fill;
    c.secondary_hover = p.fill_hover;
    c.secondary_active = p.fill_active;
    c.secondary_foreground = p.ink;
    c.success = p.success;
    c.success_hover = p.success;
    c.success_active = p.success;
    c.success_foreground = p.on_accent;
    c.warning = p.warn;
    c.warning_hover = p.warn;
    c.warning_active = p.warn;
    c.warning_foreground = p.on_accent;
    let (bad_hover, bad_active) = if p.dark {
        (0xff8b82, 0xee6a60)
    } else {
        (0xd63a42, 0xae2229)
    };
    let (bad_hover, bad_active) = (hex(bad_hover, 1.), hex(bad_active, 1.));
    c.danger = p.bad;
    c.danger_hover = bad_hover;
    c.danger_active = bad_active;
    c.danger_foreground = p.on_accent;
    c.info = p.accent;
    c.info_hover = p.accent_hover;
    c.info_active = p.accent_active;
    c.info_foreground = p.on_accent;

    c.button = p.fill;
    c.button_hover = p.fill_hover;
    c.button_active = p.fill_active;
    c.button_foreground = p.ink;
    c.button_primary = p.primary;
    c.button_primary_hover = p.primary_hover;
    c.button_primary_active = p.primary_active;
    c.button_primary_foreground = p.on_primary;
    c.button_secondary = p.fill;
    c.button_secondary_hover = p.fill_hover;
    c.button_secondary_active = p.fill_active;
    c.button_secondary_foreground = p.ink;
    c.button_success = p.success;
    c.button_success_hover = p.success;
    c.button_success_active = p.success;
    c.button_success_foreground = p.on_accent;
    c.button_warning = p.warn;
    c.button_warning_hover = p.warn;
    c.button_warning_active = p.warn;
    c.button_warning_foreground = p.on_accent;
    c.button_danger = p.bad;
    c.button_danger_hover = bad_hover;
    c.button_danger_active = bad_active;
    c.button_danger_foreground = p.on_accent;
    c.button_info = p.accent;
    c.button_info_hover = p.accent_hover;
    c.button_info_active = p.accent_active;
    c.button_info_foreground = p.on_accent;

    c.list = p.list;
    c.list_even = p.list;
    c.list_head = p.list;
    c.list_hover = p.list_hover;
    c.list_active = p.list_active;
    c.list_active_border = p.list_active;
    c.list_highlight_foreground = p.accent;

    c.table = clear;
    c.table_head = p.surface;
    c.table_head_foreground = p.dim;
    c.table_even = clear;
    c.table_hover = p.hover;
    c.table_active = p.list_active;
    c.table_active_border = p.list_active;
    // Rows are told apart by the pointer; the lines between columns show while one is dragged.
    c.table_row_border = clear;
    c.table_foot = p.surface;
    c.table_foot_foreground = p.dim;

    c.sidebar = p.sidebar;
    c.sidebar_foreground = p.sidebar_ink;
    c.sidebar_border = p.sidebar_line;
    c.sidebar_accent = p.sidebar_active;
    c.sidebar_accent_foreground = p.sidebar_active_ink;
    c.sidebar_primary = p.primary;
    c.sidebar_primary_foreground = p.on_primary;

    c.title_bar = p.sidebar;
    c.title_bar_border = p.sidebar;
    c.status_bar = p.sidebar;
    c.status_bar_border = p.sidebar_line;

    c.tab = clear;
    c.tab_active = p.surface;
    c.tab_active_foreground = p.ink;
    c.tab_foreground = p.dim;
    c.tab_bar = clear;
    c.tab_bar_segmented = p.fill;

    c.chart_1 = p.lanes[0];
    c.chart_2 = p.lanes[1];
    c.chart_3 = p.lanes[2];
    c.chart_4 = p.lanes[3];
    c.chart_5 = p.lanes[4];
    c.chart_grid = p.hairline;
    c.chart_bullish = p.accent;
    c.chart_bearish = p.bad;
}

/// Forces `NSApp.appearance` for an explicit choice, or clears it to follow the OS.
#[cfg(target_os = "macos")]
fn set_native_appearance(appearance: Appearance) {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSAppearance, NSAppearanceNameAqua, NSAppearanceNameDarkAqua, NSApplication};

    let Some(mtm) = MainThreadMarker::new() else { return };
    let app = NSApplication::sharedApplication(mtm);
    // SAFETY: the appearance names are AppKit's own constants, read on the main thread.
    let named = unsafe {
        match appearance {
            Appearance::System => None,
            Appearance::Light => NSAppearance::appearanceNamed(NSAppearanceNameAqua),
            Appearance::Dark => NSAppearance::appearanceNamed(NSAppearanceNameDarkAqua),
        }
    };
    app.setAppearance(named.as_deref());
}

#[cfg(not(target_os = "macos"))]
fn set_native_appearance(_appearance: Appearance) {}

#[cfg(test)]
mod tests {
    #[test]
    fn the_ways_of_motion_start_at_0_end_at_1_and_never_go_back() {
        for way in [&ease_enter() as &dyn Fn(f32) -> f32, &ease_leave(), &ease_move()] {
            assert_eq!(way(0.), 0.);
            assert_eq!(way(1.), 1.);
            let mut before = 0.;
            for step in 1..=100 {
                let now = way(step as f32 / 100.);
                assert!(
                    now >= before && (0. ..=1.).contains(&now),
                    "{step}: {now} after {before}"
                );
                before = now;
            }
        }
        // Coming in is ahead of an even pace, leaving is behind it.
        assert!(ease_enter()(0.3) > 0.3);
        assert!(ease_leave()(0.3) < 0.3);
        assert!(MOTION_OUT < MOTION_IN && MOTION_IN < MOTION_MOVE);
        assert!(DIALOG_SMALL < DIALOG && DIALOG < DIALOG_LARGE);
        assert!(SHEET_NARROW < SHEET && SHEET < SHEET_WIDE);
        assert!(BUTTON_SMALL < BUTTON && BUTTON < BUTTON_LARGE);
    }

    use super::*;

    /// WCAG 2 contrast of two opaque colours.
    fn contrast(a: Hsla, b: Hsla) -> f32 {
        let light = |c: Hsla| {
            let c = c.to_rgb();
            let linear = |v: f32| {
                if v <= 0.040_45 {
                    v / 12.92
                } else {
                    ((v + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * linear(c.r) + 0.7152 * linear(c.g) + 0.0722 * linear(c.b)
        };
        let (a, b) = (light(a), light(b));
        (a.max(b) + 0.05) / (a.min(b) + 0.05)
    }

    /// Text: 4.5. Something that is seen and not read (an icon, a dot, a bar): 3.
    const TEXT: f32 = 4.5;
    const MARK: f32 = 3.;

    /// `top`, which may be see-through, as it shows on the opaque `ground`.
    fn over(top: Hsla, ground: Hsla) -> Hsla {
        let (t, g) = (top.to_rgb(), ground.to_rgb());
        let mix = |top: f32, ground: f32| top * t.a + ground * (1. - t.a);
        gpui::Rgba {
            r: mix(t.r, g.r),
            g: mix(t.g, g.g),
            b: mix(t.b, g.b),
            a: 1.,
        }
        .into()
    }

    #[test]
    fn the_main_button_is_navy_with_white_text_and_light_navy_with_dark_text_in_the_dark() {
        for p in [Palette::light(), Palette::dark()] {
            // The accent, step for step: a link and the main button are one family.
            assert_eq!(p.primary, p.accent, "dark {}", p.dark);
            assert_eq!(p.primary_hover, p.accent_hover, "dark {}", p.dark);
            assert_eq!(p.primary_active, p.accent_active, "dark {}", p.dark);
            // Not a grey: the button has a colour.
            assert!(p.primary.s > 0.4, "dark {}: {}", p.dark, p.primary.s);
            assert_ne!(p.primary, p.ink);
            // Under the pointer and while pressed it is told from the button at rest.
            assert_ne!(p.primary_hover, p.primary);
            assert_ne!(p.primary_active, p.primary);
            assert_ne!(p.primary_active, p.primary_hover);
        }
        let (light, dark) = (Palette::light(), Palette::dark());
        assert_eq!(light.on_primary, hex(0xffffff, 1.), "white text in light");
        assert!(light.primary.l < 0.35, "a dark navy in light");
        assert!(
            dark.primary.l > 0.65 && dark.on_primary.l < 0.15,
            "a light navy with dark text"
        );
    }

    #[test]
    fn a_status_colour_is_read_as_text_and_laid_as_a_soft_tint() {
        for p in [Palette::light(), Palette::dark()] {
            for color in StatusColor::ALL {
                let (name, tone) = (color.name(), p.status_tone(color));
                assert_eq!(tone.dot, p.status_color(color));
                assert_eq!(tone, p.status_tone_named(name));
                // The words of a chip: on a card, a page, a list and a column.
                for ground in [p.window, p.surface, p.list, p.column] {
                    let c = contrast(tone.text, ground);
                    assert!(c >= TEXT, "{name} as text on {ground:?}, dark {}: {c:.2}", p.dark);
                }
                // The number of a column: on the soft tint of its own colour, which lies on the
                // column; on a card too.
                assert!(tone.soft.a < 0.25, "{name}: a tint, not a fill");
                for ground in [p.column, p.surface] {
                    let tint = over(tone.soft, ground);
                    let c = contrast(tone.text, tint);
                    assert!(c >= TEXT, "{name} on its tint, dark {}: {c:.2}", p.dark);
                    let c = contrast(tint, ground);
                    assert!(
                        (1.1..1.6).contains(&c),
                        "{name}: the tint is soft, but there; dark {}: {c:.2}",
                        p.dark
                    );
                }
                // The dot beside the words: on the card and on the column.
                for ground in [p.surface, p.column] {
                    assert!(contrast(tone.dot, ground) >= MARK, "{name}, dark {}", p.dark);
                }
            }
            // Two statuses are told apart as text and as a tint too.
            for list in [p.status_text, p.status_soft] {
                for (at, a) in list.iter().enumerate() {
                    assert!(list[at + 1..].iter().all(|b| a != b), "dark {}", p.dark);
                }
            }
            assert_eq!(p.status_tone_named("pink"), p.status_tone(StatusColor::Grey));
        }
    }

    #[test]
    fn the_side_regions_are_white_in_light_and_one_soft_step_from_the_page_in_the_dark() {
        let (light, dark) = (Palette::light(), Palette::dark());
        let white = hex(0xffffff, 1.);
        assert_eq!([light.window, light.sidebar, light.rail, light.list], [white; 4]);
        // The rail and the sidebar are one ground: the buttons of macOS lie over both.
        assert_eq!(dark.rail, dark.sidebar);
        let c = contrast(dark.window, dark.sidebar);
        assert!(
            dark.window.l > dark.sidebar.l && (1.01..1.06).contains(&c),
            "one soft step: {c:.3}"
        );
        for p in [light, dark] {
            // The chosen row of the sidebar is filled, and softly.
            let c = contrast(p.sidebar, p.sidebar_active);
            assert!((1.05..1.25).contains(&c), "dark {}: {c:.3}", p.dark);
            // A column of the board begins with its own colour and never gets darker.
            assert_eq!(p.board_grad[0], p.column);
            assert!(p.board_grad[1].l >= p.column.l);
        }
        // Its grey is seen on the white page, and is a light one.
        let c = contrast(light.window, light.column);
        assert!((1.03..1.08).contains(&c), "{c:.3}");
    }

    #[test]
    fn every_text_colour_is_readable_where_it_is_used() {
        for p in [Palette::light(), Palette::dark()] {
            let stops = [p.page_grad, p.board_grad].into_iter().flatten();
            let pages = [p.window, p.surface, p.list, p.muted, p.fill, p.list_active, p.column];
            let grounds = pages
                .into_iter()
                .chain([p.sidebar, p.sidebar_active, p.rail])
                .chain(stops.clone());
            for (name, ink) in [("ink", p.ink), ("dim", p.dim)] {
                for ground in grounds.clone() {
                    let c = contrast(ink, ground);
                    assert!(c >= TEXT, "{name} on {ground:?}, dark {}: {c:.2}", p.dark);
                }
            }
            for ground in [p.sidebar, p.sidebar_active, p.rail] {
                assert!(contrast(p.sidebar_ink, ground) >= TEXT);
            }
            assert!(contrast(p.sidebar_active_ink, p.sidebar_active) >= TEXT);
            for (name, ink) in [
                ("accent", p.accent),
                ("success", p.success),
                ("warn", p.warn),
                ("bad", p.bad),
                ("model", p.model),
            ] {
                // The model's badge is on pages only; the others are on a header and a column too.
                let more = stops.clone().filter(|_| name != "model");
                // A link stands at the foot of a column of the board.
                let column = (name == "accent").then_some(p.column);
                for ground in [p.window, p.surface, p.list].into_iter().chain(more).chain(column) {
                    let c = contrast(ink, ground);
                    assert!(c >= TEXT, "{name} on {ground:?}, dark {}: {c:.2}", p.dark);
                }
            }
            for ground in [p.accent, p.accent_hover, p.accent_active, p.bad]
                .into_iter()
                .chain(p.navy_grad)
            {
                let c = contrast(p.on_accent, ground);
                assert!(c >= TEXT, "text on navy, dark {}: {c:.2}", p.dark);
            }
            for ground in [p.primary, p.primary_hover, p.primary_active] {
                let c = contrast(p.on_primary, ground);
                assert!(c >= TEXT, "text on the main button, dark {}: {c:.2}", p.dark);
            }
            // A filter that is on, and a link under the pointer at the foot of a column: the
            // accent on its own soft tint.
            for ground in [p.window, p.column] {
                let tint = over(p.accent_soft, ground);
                for ink in [p.accent, p.accent_hover] {
                    let c = contrast(ink, tint);
                    assert!(c >= TEXT, "the accent on its tint, dark {}: {c:.2}", p.dark);
                }
            }
        }
    }

    #[test]
    fn what_is_seen_and_not_read_stands_out_from_its_ground() {
        for p in [Palette::light(), Palette::dark()] {
            let stops = [p.page_grad, p.board_grad].into_iter().flatten();
            // An icon at rest: on a page, a list, the sidebar, the rail, a header and a column.
            for ground in [p.window, p.surface, p.list, p.sidebar, p.rail, p.column]
                .into_iter()
                .chain(stops)
            {
                let c = contrast(p.icon, ground);
                assert!(c >= MARK, "an icon on {ground:?}, dark {}: {c:.2}", p.dark);
            }
            // The main button on what it stands on.
            for ground in [p.window, p.surface, p.list, p.sidebar] {
                assert!(contrast(p.primary, ground) >= MARK);
            }
            // A bar of progress on its page and in its track.
            for stop in p.navy_grad {
                for ground in [p.window, p.surface, p.muted] {
                    let c = contrast(stop, ground);
                    assert!(c >= MARK, "progress on {ground:?}, dark {}: {c:.2}", p.dark);
                }
            }
            // The dot of a status: on a page, a card, a badge and a column of the board.
            for color in StatusColor::ALL {
                for ground in [p.window, p.surface, p.list, p.muted].into_iter().chain(p.board_grad) {
                    let c = contrast(p.status_color(color), ground);
                    assert!(c >= MARK, "{} on {ground:?}, dark {}: {c:.2}", color.name(), p.dark);
                }
            }
        }
    }

    #[test]
    fn a_status_keeps_its_colour_by_name() {
        let p = Palette::light();
        for (at, color) in StatusColor::ALL.into_iter().enumerate() {
            assert_eq!(color as usize, at);
            assert_eq!(StatusColor::from_name(color.name()), Some(color));
            assert_eq!(p.status_named(color.name()), p.status[at]);
        }
        let names = StatusColor::ALL.map(StatusColor::name);
        assert_eq!(
            names,
            ["grey", "navy", "blue", "teal", "green", "amber", "red", "violet"]
        );
        assert_eq!(StatusColor::from_name("pink"), None);
        assert_eq!(p.status_named("pink"), p.status_color(StatusColor::Grey));
        // Two statuses are told apart by their colour.
        for p in [Palette::light(), Palette::dark()] {
            for (at, a) in p.status.iter().enumerate() {
                assert!(p.status[at + 1..].iter().all(|b| a != b), "dark {}", p.dark);
            }
        }
    }

    #[test]
    fn columns_are_told_apart_by_their_line() {
        for p in [Palette::light(), Palette::dark()] {
            for (ground, line) in [
                (p.sidebar, p.sidebar_line),
                (p.rail, p.sidebar_line),
                (p.window, p.hairline),
                (p.surface, p.hairline),
                // The header strip ends on a line.
                (p.page_grad[1], p.hairline),
                // The border of a column of the board, and the line under its head.
                (p.column, p.hairline),
            ] {
                let c = contrast(ground, line);
                assert!((1.1..1.6).contains(&c), "light, but there: {c:.2}");
            }
        }
    }

    #[test]
    fn a_spring_starts_at_rest_ends_in_its_place_and_goes_a_little_past_it() {
        let spring = spring();
        assert_eq!(spring(0.), 0.);
        assert_eq!(spring(1.), 1.);
        let way: Vec<f32> = (0..=100).map(|step| spring(step as f32 / 100.)).collect();
        let most = way.iter().copied().fold(0., f32::max);
        assert!((1.02..1.12).contains(&most), "past its place, and not far: {most}");
        assert!(way.iter().all(|at| *at >= 0.), "never behind where it began");
        // Close to its place well before the end: the last step is no jump.
        assert!((way[99] - 1.).abs() < 0.01, "{}", way[99]);
        assert!(MOTION_SPRING > MOTION_SLOW);
    }

    #[test]
    fn the_widths_add_up() {
        assert_eq!(px(RAIL), RAIL_WIDTH);
        assert_eq!(px(SIDEBAR), SIDEBAR_WIDTH);
        assert_eq!(px(PAGE_SIDE), XXL);
        assert_eq!(PAGE_MIN, 744.);
        assert_eq!(page_width(WINDOW_DEFAULT.0), 1024.);
        assert_eq!(RAIL_WIDTH, TITLEBAR, "a place of the rail is a square");
        assert!(WINDOW_MIN.0 < WINDOW_DEFAULT.0 && WINDOW_MIN.1 < WINDOW_DEFAULT.1);
    }
}
