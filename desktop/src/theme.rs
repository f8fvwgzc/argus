//! Palette, type scale, spacing and light/dark handling (DESIGN.md section 2, "Design system").
//!
//! Sizes and spacing follow Wake (<https://github.com/iAmCorey/Wake>, MIT, see
//! `THIRD_PARTY_NOTICES.md`). The colours are Argus' own: white pages, a sidebar and a list one
//! soft step below them, a light line between the columns, greys of one cool hue, one blue, and
//! only three text colours. The gpui-component theme is overwritten with the same palette so its
//! buttons, tables, tabs and menus match. Light is the default; a choice in Settings also sets
//! `NSApp.appearance`, so the traffic lights and native menus agree with the colours.
//!
//! Views read colours with [`palette`] and copy them into locals before building listeners.

use std::sync::Arc;

use gpui::{App, FontFeatures, Global, Hsla, Pixels, SharedString, WindowAppearance, px, rgba};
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

/// Panels, dialogs, cards.
pub const RADIUS_CARD: Pixels = px(12.);
/// Rows, inputs, boxes inside a page.
pub const RADIUS_ROW: Pixels = px(8.);
/// Buttons.
pub const RADIUS_BUTTON: Pixels = px(6.);
/// Badges.
pub const RADIUS_BADGE: Pixels = px(4.);

/// The title bar over the sidebar and the first row of a reading area.
pub const TITLEBAR: Pixels = px(44.);
/// The sidebar.
pub const SIDEBAR_WIDTH: Pixels = px(224.);
/// The list column.
pub const LIST_WIDTH: Pixels = px(336.);
/// Widest text column.
pub const READING_WIDTH: Pixels = px(720.);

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

/// Lane colours, the same in both modes.
const SERIES: [u32; 6] = [0x7a8dff, 0x2db6c8, 0xc98a2e, 0x3aae8c, 0xb05ce6, 0xe4739e];

impl Palette {
    /// Dark palette: the light one's hue, each step towards the reading area a little lighter.
    pub fn dark() -> Self {
        let accent = 0x5b8cff;
        Self {
            dark: true,
            window: hex(0x1a1b1f, 1.),
            surface: hex(0x1f2126, 1.),
            sidebar: hex(0x141519, 1.),
            sidebar_ink: hex(0xc9ccd4, 1.),
            sidebar_line: hex(0x26282e, 1.),
            sidebar_active: hex(0x2a2d34, 1.),
            sidebar_active_ink: hex(0xf2f3f6, 1.),
            list: hex(0x17181c, 1.),
            list_hover: hex(0x22242a, 1.),
            list_active: hex(0x263350, 1.),
            hairline: hex(0x2c2e35, 1.),
            line_strong: hex(0x3b3e47, 1.),
            muted: hex(0x2a2c32, 1.),
            hover: hex(0xffffff, 0.04),
            fill: hex(0x282a30, 1.),
            fill_hover: hex(0x32353c, 1.),
            fill_active: hex(0x3a3d46, 1.),
            ink: hex(0xeceef2, 1.),
            dim: hex(0xa3a9b6, 1.),
            accent: hex(accent, 1.),
            accent_hover: hex(0x6d99ff, 1.),
            accent_active: hex(0x4a7cf0, 1.),
            accent_soft: hex(accent, 0.16),
            on_accent: hex(0x0d1220, 1.),
            success: hex(0x56c789, 1.),
            warn: hex(0xd9a741, 1.),
            bad: hex(0xff7a70, 1.),
            model: hex(0xd97757, 1.),
            lanes: SERIES.map(|c| hex(c, 1.)),
            mix: [0x5b86f7, 0x1ba3a8, 0xc9821f, 0xa45ad6].map(|c| hex(c, 1.)),
        }
    }

    /// Light palette: white pages, and greys of one cool hue that stay close to them.
    pub fn light() -> Self {
        let accent = 0x3366f0;
        Self {
            dark: false,
            window: hex(0xffffff, 1.),
            surface: hex(0xffffff, 1.),
            sidebar: hex(0xf6f7f9, 1.),
            sidebar_ink: hex(0x3c4250, 1.),
            sidebar_line: hex(0xe6e8ed, 1.),
            sidebar_active: hex(0xe8eaef, 1.),
            sidebar_active_ink: hex(0x1b1e25, 1.),
            list: hex(0xfafbfc, 1.),
            list_hover: hex(0xf1f2f5, 1.),
            list_active: hex(0xe9effe, 1.),
            hairline: hex(0xe8eaee, 1.),
            line_strong: hex(0xdcdfe5, 1.),
            muted: hex(0xf0f1f4, 1.),
            hover: hex(0x1b1e25, 0.035),
            fill: hex(0xf0f1f4, 1.),
            fill_hover: hex(0xe6e8ed, 1.),
            fill_active: hex(0xdcdfe5, 1.),
            ink: hex(0x1b1e25, 1.),
            dim: hex(0x5f6675, 1.),
            accent: hex(accent, 1.),
            accent_hover: hex(0x4a78f5, 1.),
            accent_active: hex(0x2857d8, 1.),
            accent_soft: hex(accent, 0.09),
            on_accent: hex(0xffffff, 1.),
            success: hex(0x18794e, 1.),
            warn: hex(0x9a5b00, 1.),
            bad: hex(0xc62a32, 1.),
            model: hex(0xb4532f, 1.),
            lanes: SERIES.map(|c| hex(c, 1.)),
            mix: [accent, 0x1ba3a8, 0xd98a1f, 0xa45ad6].map(|c| hex(c, 1.)),
        }
    }

    /// `ink` at another opacity.
    pub fn ink_alpha(&self, alpha: f32) -> Hsla {
        Hsla { a: alpha, ..self.ink }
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

/// Re-reads the OS appearance and reapplies the palette if the mode changed. Called from the
/// windows' appearance observers.
pub fn sync(cx: &mut App) {
    let choice = appearance(cx);
    let dark = match choice {
        Appearance::Light => false,
        Appearance::Dark => true,
        Appearance::System => matches!(
            cx.window_appearance(),
            WindowAppearance::Dark | WindowAppearance::VibrantDark
        ),
    };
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

fn apply_palette(theme: &mut Theme, p: &Palette, mono: SharedString) {
    let clear = Hsla::transparent_black();
    let white = hex(0xffffff, 1.);

    theme.font_family = FONT.into();
    theme.font_size = BODY;
    theme.mono_font_family = mono;
    theme.mono_font_size = MESSAGE;
    theme.radius = RADIUS_ROW;
    theme.radius_lg = RADIUS_CARD;
    theme.shadow = true;
    // Focus only colours the border: a ring around the box is cut off by every rounded parent.
    theme.focus_ring = false;
    // A scroll bar shows while its content moves, and not at rest.
    theme.scrollbar_mode = ScrollbarMode::Scrolling;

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
    c.switch = p.ink_alpha(0.18);
    c.switch_thumb = white;
    c.scrollbar = clear;
    c.scrollbar_thumb = hex(if p.dark { 0x3b3e47 } else { 0xd3d6dd }, 1.);
    c.scrollbar_thumb_hover = hex(if p.dark { 0x4a4e59 } else { 0xb9bdc7 }, 1.);
    c.drag_border = p.accent;
    c.drop_target = p.accent_soft;

    c.primary = p.accent;
    c.primary_hover = p.accent_hover;
    c.primary_active = p.accent_active;
    c.primary_foreground = p.on_accent;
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
    c.button_primary = p.accent;
    c.button_primary_hover = p.accent_hover;
    c.button_primary_active = p.accent_active;
    c.button_primary_foreground = p.on_accent;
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
    c.sidebar_primary = p.accent;
    c.sidebar_primary_foreground = p.on_accent;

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

    #[test]
    fn every_text_colour_is_readable_where_it_is_used() {
        for p in [Palette::light(), Palette::dark()] {
            let pages = [p.window, p.surface, p.list, p.muted, p.fill, p.list_active];
            for (name, ink) in [("ink", p.ink), ("dim", p.dim)] {
                for ground in pages.into_iter().chain([p.sidebar, p.sidebar_active]) {
                    let c = contrast(ink, ground);
                    assert!(c >= 4.5, "{name} on {ground:?}, dark {}: {c:.2}", p.dark);
                }
            }
            for ground in [p.sidebar, p.sidebar_active] {
                assert!(contrast(p.sidebar_ink, ground) >= 4.5);
            }
            for (name, ink) in [
                ("accent", p.accent),
                ("success", p.success),
                ("warn", p.warn),
                ("bad", p.bad),
                ("model", p.model),
            ] {
                for ground in [p.window, p.surface, p.list] {
                    let c = contrast(ink, ground);
                    assert!(c >= 4.5, "{name} on {ground:?}, dark {}: {c:.2}", p.dark);
                }
            }
            for ground in [p.accent, p.accent_active, p.bad] {
                let c = contrast(p.on_accent, ground);
                assert!(c >= 4.5, "text on a button, dark {}: {c:.2}", p.dark);
            }
        }
    }

    #[test]
    fn columns_are_told_apart_by_their_line() {
        for p in [Palette::light(), Palette::dark()] {
            for (ground, line) in [(p.sidebar, p.sidebar_line), (p.window, p.hairline)] {
                let c = contrast(ground, line);
                assert!((1.1..1.6).contains(&c), "light, but there: {c:.2}");
            }
        }
    }
}
