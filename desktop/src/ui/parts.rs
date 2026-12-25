//! The building blocks every page is made of: sidebar rows, the page header, list rows, the
//! header over what is read, badges, cards, statistics (DESIGN.md section 2).
//!
//! Layout, sizes and behaviour follow Wake (<https://github.com/iAmCorey/Wake>, MIT, see
//! `THIRD_PARTY_NOTICES.md`). Columns are told apart by a light line, rows by a filled round
//! background when selected, and everything in the sidebar starts on one vertical axis: the
//! centre of the red traffic light.

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, Hsla, InteractiveElement as _, IntoElement, MouseButton,
    ParentElement as _, Pixels, RenderOnce, SharedString, Stateful, StatefulInteractiveElement as _, Styled as _,
    Window, div, px, relative,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::menu::PopupMenuItem;
use gpui_component::tab::{Tab, TabBar};
use gpui_component::tooltip::Tooltip;
use gpui_component::{Disableable as _, Icon, Sizable as _, Size, h_flex, v_flex};

use super::icons;
use crate::app::app_state;
use crate::state::Place;
use crate::theme::{self, Palette};

/// Margin of the sidebar's rows.
pub const SIDEBAR_EDGE: f32 = 10.;
/// The axis of the sidebar: the centre of the red traffic light.
const LEAD_AXIS: f32 = 26.75;
/// Width of the icon slot of a row.
const LEAD_BOX: f32 = 18.;
/// Icons of rows and group heads.
const NAV_ICON: f32 = 15.;
/// Rows of a group start this much further in.
const SUB_INDENT: f32 = 12.;
/// Buttons of the sidebar's toolbar: six pages and the settings fit next to each other.
const FOOTER_BUTTON: f32 = 26.;
/// Height of the sidebar's toolbar.
pub const FOOTER_HEIGHT: Pixels = px(43.);
/// A full page's margin, and a list column's.
pub const PAGE_INSET: Pixels = theme::XXL;
pub const LIST_INSET: Pixels = theme::LG;
/// Width of a menu whose rows have more than a name.
pub const MENU_ROW: Pixels = px(280.);

/// The padding that puts something `lead` wide, inside a box `edge` from the left, on the axis.
pub const fn axis_inset(lead: f32, edge: f32) -> Pixels {
    px(LEAD_AXIS - lead / 2. - edge)
}

fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static {
    let text = text.into();
    move |window, cx| Tooltip::new(text.clone()).build(window, cx)
}

/// An item of a menu with quiet lines under its name: what it does, or what it is now.
pub fn menu_item(name: impl Into<SharedString>, lines: &[SharedString], p: &Palette) -> PopupMenuItem {
    let (name, lines, dim) = (name.into(), lines.to_vec(), p.dim);
    let spoken = name.clone();
    PopupMenuItem::element(move |_, _| {
        let lines = lines.iter().cloned();
        v_flex()
            .w(MENU_ROW)
            .py(theme::XS)
            .child(div().truncate().child(name.clone()))
            .children(lines.map(|line| div().text_size(theme::LABEL).text_color(dim).child(line)))
    })
    .accessibility_label(spoken)
}

// ------------------------------------------------------------------------------------------
// The top left of the window
// ------------------------------------------------------------------------------------------

/// Where the traffic lights end, with the room after them.
const LIGHTS_END: Pixels = px(90.);
/// Buttons next to the traffic lights, and the gap between them.
const CONTROL: Pixels = px(28.);
const CONTROL_GAP: Pixels = px(2.);

/// Left edge of the buttons: after the traffic lights, or where those are in full screen.
fn controls_start(fullscreen: bool) -> Pixels {
    if fullscreen {
        axis_inset(CONTROL.as_f32(), 0.)
    } else {
        LIGHTS_END
    }
}

/// Room the buttons take from the left edge of the window.
fn controls_room(fullscreen: bool) -> Pixels {
    controls_start(fullscreen) + CONTROL * 3. + CONTROL_GAP * 2. + theme::MD
}

/// Hide or show the sidebar, back, forward: over the sidebar's title, and over the first column
/// while the sidebar is hidden.
#[derive(IntoElement)]
pub struct WindowControls;

impl RenderOnce for WindowControls {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = app_state(cx);
        let (hidden, back, forward) = {
            let s = state.read(cx);
            let words = |verb: &str, place: Option<&Place>, key: &str| match place {
                Some(place) => format!("{verb} to {} ({key})", place.section.label()),
                None => format!("{verb} ({key})"),
            };
            (
                s.prefs.sidebar_hidden,
                (s.back_to().is_some(), words("Back", s.back_to(), "⌘[")),
                (s.forward_to().is_some(), words("Forward", s.forward_to(), "⌘]")),
            )
        };
        let button = |id: &'static str, icon: Icon, words: String| icon_button(id, icon, words).size(CONTROL);
        let (to_back, to_forward) = (state.clone(), state.clone());
        moves_window(h_flex())
            .flex_none()
            .h(theme::TITLEBAR)
            .pl(controls_start(window.is_fullscreen()))
            .gap(CONTROL_GAP)
            .child(
                button(
                    "window-sidebar",
                    icons::panel_left(),
                    format!("{} the sidebar (⌘B)", if hidden { "Show" } else { "Hide" }),
                )
                .on_click(move |_, _, cx| state.update(cx, |s, cx| s.toggle_sidebar(cx))),
            )
            .child(
                button("window-back", icons::chevron_left(), back.1)
                    .disabled(!back.0)
                    .on_click(move |_, _, cx| to_back.update(cx, |s, cx| s.go_back(cx))),
            )
            .child(
                button("window-forward", icons::chevron_right(), forward.1)
                    .disabled(!forward.0)
                    .on_click(move |_, _, cx| to_forward.update(cx, |s, cx| s.go_forward(cx))),
            )
    }
}

/// Keeps [`WindowControls`] free of a header's words while the sidebar is hidden and the header
/// is that of the first column. It takes no room otherwise.
#[derive(IntoElement)]
struct Corner {
    /// The header of the column left of the page, not of the page.
    first: bool,
    /// Over the header's row with this height; else before its first item, which has this much
    /// room on its left already.
    over: Option<Pixels>,
    inset: Pixels,
    /// The gap of the row this is in.
    gap: Pixels,
}

impl RenderOnce for Corner {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let first = {
            let state = app_state(cx).read(cx);
            state.prefs.sidebar_hidden && self.first == state.has_first_column()
        };
        let spacer = div().flex_none();
        match self.over {
            _ if !first => spacer.mr(-self.gap),
            Some(height) => spacer.w_full().h(height),
            None => spacer.w(controls_room(window.is_fullscreen()) - self.inset - self.gap),
        }
    }
}

/// [`WindowControls`]' room at the start of the bar over the details of an issue, `inset` from the
/// left edge of the window.
pub fn details_corner(inset: Pixels) -> impl IntoElement {
    Corner {
        first: true,
        over: None,
        inset,
        gap: Pixels::ZERO,
    }
}

/// Width of the sidebar, nothing while it is hidden.
pub fn sidebar_width(cx: &App) -> Pixels {
    if app_state(cx).read(cx).prefs.sidebar_hidden {
        Pixels::ZERO
    } else {
        theme::SIDEBAR_WIDTH
    }
}

// ------------------------------------------------------------------------------------------
// Sidebar
// ------------------------------------------------------------------------------------------

/// The page's name at the top of the sidebar; its first letter sits on the axis.
pub fn sidebar_title(title: &'static str, window: &Window) -> Div {
    let inset = title.chars().next().map_or(Pixels::ZERO, |first| {
        let mut font = window.text_style().font();
        font.weight = FontWeight::SEMIBOLD;
        let text = window.text_system();
        let width = text.layout_width(text.resolve_font(&font), theme::HEADING, first);
        (px(LEAD_AXIS) - width / 2.).max(Pixels::ZERO)
    });
    div()
        .pl(inset)
        .text_size(theme::HEADING)
        .font_weight(FontWeight::SEMIBOLD)
        .truncate()
        .child(title)
}

/// A field that opens the search: icon, words, shortcut.
pub fn search_field(id: &'static str, words: &'static str, key: &'static str, p: &Palette) -> Stateful<Div> {
    let p = *p;
    h_flex()
        .id(id)
        .h(px(32.))
        .px(px(SIDEBAR_EDGE))
        .gap(theme::SM)
        .rounded(theme::RADIUS_ROW)
        .border_1()
        .border_color(p.sidebar_line)
        .bg(p.surface)
        .text_size(theme::CAPTION)
        .text_color(p.dim)
        .cursor_pointer()
        .hover(move |s| {
            s.border_color(p.line_strong)
                .text_size(theme::CAPTION)
                .text_color(p.ink)
        })
        .active(move |s| s.bg(p.fill).text_size(theme::CAPTION).text_color(p.ink))
        .child(icons::search().size(px(13.)).flex_none())
        .child(div().flex_1().min_w_0().truncate().child(words))
        .child(div().flex_none().text_size(theme::LABEL).text_color(p.dim).child(key))
}

/// A row of the sidebar.
pub struct SidebarRow {
    pub icon: Icon,
    pub label: SharedString,
    pub active: bool,
    /// A row inside a group: lower, smaller, further in.
    pub sub: bool,
    /// The number behind the label.
    pub count: Option<i64>,
    /// A dot or a word before the number.
    pub mark: Option<AnyElement>,
}

impl SidebarRow {
    pub fn new(icon: Icon, label: impl Into<SharedString>, active: bool) -> Self {
        Self {
            icon,
            label: label.into(),
            active,
            sub: false,
            count: None,
            mark: None,
        }
    }

    pub fn sub(mut self) -> Self {
        self.sub = true;
        self
    }

    /// The number behind the label; nothing for zero.
    pub fn count(mut self, count: i64) -> Self {
        self.count = (count > 0).then_some(count);
        self
    }

    pub fn mark(mut self, mark: Option<AnyElement>) -> Self {
        self.mark = mark;
        self
    }

    /// The row; add `on_click` and a tooltip.
    pub fn build(self, id: impl Into<ElementId>, p: &Palette) -> Stateful<Div> {
        let Self {
            icon,
            label,
            active,
            sub,
            count,
            mark,
        } = self;
        let (fill, hover) = (
            p.sidebar_active,
            Hsla {
                a: 0.55,
                ..p.sidebar_active
            },
        );
        let inset = axis_inset(LEAD_BOX, SIDEBAR_EDGE) + px(if sub { SUB_INDENT } else { 0. });
        h_flex()
            .id(id)
            .h(px(if sub { 26. } else { 32. }))
            .flex_none()
            .w_full()
            .pl(inset)
            .pr(px(SIDEBAR_EDGE))
            .gap(theme::ICON_GAP)
            .rounded(theme::RADIUS_ROW)
            .cursor_pointer()
            .when(active, |s| s.bg(fill).text_color(p.sidebar_active_ink))
            .when(!active, |s| {
                s.text_color(p.sidebar_ink)
                    .hover(move |s| s.bg(hover))
                    .active(move |s| s.bg(fill))
            })
            .child(h_flex().flex_none().w(px(LEAD_BOX)).justify_center().child(
                icon.size(px(if sub { 14. } else { NAV_ICON })).text_color(if active {
                    p.sidebar_active_ink
                } else {
                    p.dim
                }),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(if sub { theme::CAPTION } else { theme::BODY })
                    .child(label),
            )
            .children(mark)
            .children(count.map(|n| {
                div()
                    .flex_none()
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .font_features(theme::tabular())
                    .child(super::widgets::n(n))
            }))
    }
}

/// The head of a group of rows: a chevron and its name. Opens and closes the group.
pub fn group_header(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    open: bool,
    p: &Palette,
) -> Stateful<Div> {
    let ink = p.ink;
    h_flex()
        .id(id)
        .flex_none()
        .h(px(32.))
        .pl(axis_inset(NAV_ICON, SIDEBAR_EDGE))
        .pr(px(SIDEBAR_EDGE))
        .gap(theme::ICON_GAP)
        .text_size(theme::BODY)
        .text_color(p.dim)
        .cursor_pointer()
        .hover(move |s| s.text_size(theme::BODY).text_color(ink))
        .active(|s| s.opacity(0.7))
        .child(
            if open {
                icons::chevron_down()
            } else {
                icons::chevron_right()
            }
            .size(px(NAV_ICON)),
        )
        .child(label.into())
}

/// An icon button of the sidebar's toolbar. `dot` marks work in progress.
pub fn toolbar_button(
    id: impl Into<ElementId>,
    icon: Icon,
    active: bool,
    words: impl Into<SharedString>,
    dot: Option<AnyElement>,
    p: &Palette,
) -> Stateful<Div> {
    let p = *p;
    h_flex()
        .id(id)
        .relative()
        .flex_none()
        .size(px(FOOTER_BUTTON))
        .justify_center()
        .rounded(theme::RADIUS_BUTTON)
        .cursor_pointer()
        .when(active, |s| s.bg(p.sidebar_active).text_color(p.sidebar_active_ink))
        .when(!active, |s| {
            s.text_color(p.dim)
                .hover(move |s| s.bg(p.fill_hover).text_color(p.ink))
                .active(move |s| s.bg(p.fill_active))
        })
        .tooltip(tip(words))
        .child(icon.size(px(14.)))
        .children(dot.map(|dot| div().absolute().top(px(3.)).right(px(3.)).child(dot)))
}

/// Left padding of the toolbar: the first icon sits on the axis.
pub fn toolbar_inset() -> Pixels {
    axis_inset(FOOTER_BUTTON, 0.)
}

/// Left padding of the status line over the toolbar, whose lead is 12 px wide.
pub fn status_inset() -> Pixels {
    axis_inset(12., 0.)
}

// ------------------------------------------------------------------------------------------
// Headers
// ------------------------------------------------------------------------------------------

/// Lets the window be moved by an element at its top, as by a title bar. A button in it that took
/// the press keeps it.
fn moves_window(element: Div) -> Div {
    element.on_mouse_down(MouseButton::Left, |event, window, _| {
        if window.default_prevented() {
            return;
        }
        if event.click_count == 2 {
            window.titlebar_double_click();
        } else {
            window.start_window_move();
        }
    })
}

/// The head of a list column or a full page: title, a quiet line under it, buttons on the right.
pub fn page_header(
    title: impl Into<SharedString>,
    subtitle: impl Into<SharedString>,
    actions: Vec<AnyElement>,
    inset: Pixels,
    p: &Palette,
) -> Div {
    let subtitle: SharedString = subtitle.into();
    let row = h_flex()
        .w_full()
        .flex_none()
        .h(px(88.))
        .px(inset)
        .gap(theme::SM)
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(2.))
                .child(
                    div()
                        .text_size(theme::TITLE)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(p.ink)
                        .truncate()
                        .child(title.into()),
                )
                .when(!subtitle.is_empty(), |s| {
                    s.child(
                        div()
                            .text_size(theme::LABEL)
                            .text_color(p.dim)
                            .font_features(theme::tabular())
                            .truncate()
                            .child(subtitle),
                    )
                }),
        )
        .child(h_flex().flex_none().gap(theme::XS).children(actions));
    moves_window(v_flex())
        .w_full()
        .flex_none()
        .child(Corner {
            first: inset == LIST_INSET,
            over: Some(px(28.)),
            inset,
            gap: Pixels::ZERO,
        })
        .child(row)
}

/// A quiet icon button of a header.
pub fn icon_button(id: impl Into<ElementId>, icon: Icon, words: impl Into<SharedString>) -> Button {
    Button::new(id)
        .icon(icon)
        .ghost()
        // The icon is three quarters of the button's size.
        .with_size(Size::Size(px(20.)))
        .size(px(28.))
        .rounded(theme::RADIUS_BUTTON)
        .tooltip(words.into())
}

/// The refresh button of a page or a list.
pub fn refresh_button(
    id: &'static str,
    loading: bool,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    icon_button(id, icons::refresh(), "Refresh (⌘R)")
        .loading(loading)
        .on_click(on_click)
        .into_any_element()
}

/// The header over what is read: where it belongs and the buttons, the title, the facts.
pub struct ReaderHeader {
    pub id: &'static str,
    /// Quiet items on the first line, left.
    pub lead: Vec<AnyElement>,
    /// Buttons on the first line, right.
    pub actions: Vec<AnyElement>,
    pub title: AnyElement,
    /// Quiet lines under the title.
    pub meta: Vec<AnyElement>,
}

impl ReaderHeader {
    pub fn build(self, p: &Palette) -> Stateful<Div> {
        let Self {
            id,
            lead,
            actions,
            title,
            meta,
        } = self;
        v_flex()
            .id(id)
            .flex_none()
            .w_full()
            .bg(p.window)
            .px(theme::XXL)
            .pb(theme::SM)
            .border_b_1()
            .border_color(p.hairline)
            .child(
                moves_window(h_flex())
                    .w_full()
                    .h(theme::TITLEBAR)
                    .gap(theme::MD)
                    .child(Corner {
                        first: false,
                        over: None,
                        inset: theme::XXL,
                        gap: theme::MD,
                    })
                    .child(
                        h_flex()
                            .flex_1()
                            .min_w_0()
                            .overflow_hidden()
                            .gap(theme::ICON_GAP)
                            .text_size(theme::LABEL)
                            .text_color(p.dim)
                            .children(lead),
                    )
                    .child(h_flex().flex_none().gap(theme::XS).children(actions)),
            )
            .child(
                h_flex()
                    .w_full()
                    .min_h(theme::TITLEBAR)
                    .min_w_0()
                    .py(theme::SM)
                    .child(title),
            )
            .when(!meta.is_empty(), |s| {
                s.child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .pt(theme::SM)
                        .gap(theme::SM)
                        .text_size(theme::LABEL)
                        .text_color(p.dim)
                        .font_features(theme::tabular())
                        .children(meta),
                )
            })
    }
}

/// The title in a [`ReaderHeader`]: wraps, at most three lines.
pub fn reader_title(title: impl Into<SharedString>) -> AnyElement {
    let title: SharedString = title.into();
    div()
        .id("reader-title")
        .w_full()
        .min_w_0()
        .text_size(theme::TITLE)
        .line_height(relative(1.15))
        .font_weight(FontWeight::SEMIBOLD)
        .line_clamp(3)
        .text_ellipsis()
        .tooltip(tip(title.clone()))
        .child(title)
        .into_any_element()
}

/// A quiet item of a header: a small icon and a word.
pub fn meta_item(icon: Icon, text: impl Into<SharedString>) -> AnyElement {
    h_flex()
        .min_w_0()
        .gap(theme::XS)
        .child(icon.size(px(12.)).flex_none())
        .child(div().min_w_0().truncate().child(text.into()))
        .into_any_element()
}

// ------------------------------------------------------------------------------------------
// Lists
// ------------------------------------------------------------------------------------------

/// A two-line row of a list column: a title, then quiet facts.
pub fn list_row(
    id: impl Into<ElementId>,
    selected: bool,
    title: impl Into<SharedString>,
    meta: Vec<AnyElement>,
    p: &Palette,
) -> Stateful<Div> {
    let (hover, title) = (p.list_hover, title.into());
    v_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .flex_none()
        .rounded(theme::RADIUS_ROW)
        .px(theme::LG)
        .py(theme::MD)
        .gap(theme::XS)
        .cursor_pointer()
        .when(selected, |s| s.bg(p.list_active))
        .when(!selected, |s| s.hover(move |s| s.bg(hover)))
        .child(
            div()
                .w_full()
                .min_w_0()
                .truncate()
                .text_size(theme::BODY)
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.ink)
                .child(title),
        )
        .child(
            h_flex()
                .w_full()
                .min_w_0()
                .gap(theme::ICON_GAP)
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .font_features(theme::tabular())
                .children(meta),
        )
}

/// Pushes what follows in a list row's second line to the right.
pub fn spacer() -> AnyElement {
    div().flex_1().into_any_element()
}

/// The head of a group in a list column: its name and a line to the edge.
pub fn list_section(label: impl Into<SharedString>, p: &Palette) -> Div {
    h_flex()
        .w_full()
        .flex_none()
        .h(px(32.))
        .px(LIST_INSET)
        .pt(theme::XS)
        .gap(theme::SM)
        .text_size(theme::LABEL)
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.dim)
        .child(div().flex_none().child(label.into()))
        .child(div().h(px(1.)).flex_1().bg(Hsla { a: 0.72, ..p.hairline }))
}

/// Text tabs with a count and a line under the chosen one.
pub fn text_tabs(
    id: &'static str,
    tabs: Vec<(SharedString, Option<i64>)>,
    selected: usize,
    p: &Palette,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let on_select = std::rc::Rc::new(on_select);
    let ink = p.ink;
    h_flex()
        .flex_none()
        .gap(theme::XL)
        .children(tabs.into_iter().enumerate().map(|(ix, (label, count))| {
            let (on, pick) = (ix == selected, on_select.clone());
            h_flex()
                .id((id, ix))
                .relative()
                .h(px(34.))
                .gap(theme::ICON_GAP)
                .text_size(theme::CAPTION)
                .cursor_pointer()
                .when(on, |s| s.text_color(p.ink).font_weight(FontWeight::MEDIUM))
                .when(!on, |s| {
                    s.text_color(p.dim)
                        .hover(move |s| s.text_size(theme::CAPTION).text_color(ink))
                })
                .child(label)
                .children(count.map(|n| {
                    div()
                        .text_size(theme::LABEL)
                        .font_weight(FontWeight::NORMAL)
                        .text_color(p.dim)
                        .font_features(theme::tabular())
                        .child(super::widgets::n(n))
                }))
                .when(on, |s| {
                    s.child(
                        div()
                            .absolute()
                            .bottom_0()
                            .left_0()
                            .right_0()
                            .h(px(2.))
                            .rounded_full()
                            .bg(p.accent),
                    )
                })
                .on_click(move |_, window, cx| pick(ix, window, cx))
        }))
        .into_any_element()
}

// ------------------------------------------------------------------------------------------
// Badges and cards
// ------------------------------------------------------------------------------------------

/// A filled, quiet badge: a project, a branch. Counts are plain numbers.
pub fn badge(text: impl Into<SharedString>, p: &Palette) -> AnyElement {
    div()
        .px(px(6.))
        .py(px(1.))
        .rounded(theme::RADIUS_BADGE)
        .bg(p.muted)
        .text_color(p.dim)
        .font_weight(FontWeight::MEDIUM)
        .truncate()
        .child(text.into())
        .into_any_element()
}

/// A badge that is only an outline: a model, a client, a source.
pub fn outline_badge(text: impl Into<SharedString>, color: Hsla) -> AnyElement {
    div()
        .min_w_0()
        .px(px(6.))
        .py(px(1.))
        .rounded(theme::RADIUS_BADGE)
        .border_1()
        .border_color(color)
        .text_color(color)
        .font_weight(FontWeight::MEDIUM)
        .truncate()
        .child(text.into())
        .into_any_element()
}

/// The centred placeholder of a page with nothing in it.
pub fn empty_card(
    icon: Icon,
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
    action: Option<AnyElement>,
    p: &Palette,
) -> AnyElement {
    h_flex()
        .size_full()
        .justify_center()
        .p(theme::XXL)
        .child(
            div()
                .w_full()
                .max_w(px(360.))
                .p(theme::XXL)
                .rounded(theme::RADIUS_CARD)
                .bg(p.surface)
                .child(placeholder(icon, title, text, action, p)),
        )
        .into_any_element()
}

/// A round icon, a title and a sentence: what [`empty_card`] shows, for places with no room.
pub fn placeholder(
    icon: Icon,
    title: impl Into<SharedString>,
    text: impl Into<SharedString>,
    action: Option<AnyElement>,
    p: &Palette,
) -> AnyElement {
    let text: SharedString = text.into();
    v_flex()
        .w_full()
        .items_center()
        .gap(theme::MD)
        .child(
            h_flex()
                .flex_none()
                .size(px(56.))
                .justify_center()
                .rounded_full()
                .bg(p.muted)
                .child(icon.size(px(24.)).text_color(p.dim)),
        )
        .child(
            div()
                .text_center()
                .text_size(theme::BODY)
                .font_weight(FontWeight::MEDIUM)
                .text_color(p.ink)
                .child(title.into()),
        )
        .when(!text.is_empty(), |s| {
            s.child(
                div()
                    .w_full()
                    .text_center()
                    .text_size(theme::CAPTION)
                    .text_color(p.dim)
                    .child(text),
            )
        })
        .children(action)
        .into_any_element()
}

/// The closed or open head of something folded away in a conversation: thinking, tool calls.
pub fn fold_head(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    summary: impl Into<SharedString>,
    open: bool,
    p: &Palette,
) -> Stateful<Div> {
    let ink = p.ink;
    const SIZE: Pixels = px(11.5);
    h_flex()
        .id(id)
        .w_full()
        .min_w_0()
        .gap(theme::ICON_GAP)
        .px(theme::MD)
        .py(theme::SM)
        .cursor_pointer()
        .text_size(SIZE)
        .text_color(p.dim)
        .hover(move |s| s.text_size(SIZE).text_color(ink))
        .child(
            if open {
                icons::chevron_down()
            } else {
                icons::chevron_right()
            }
            .size(px(11.))
            .flex_none(),
        )
        .map(|s| {
            let (label, summary): (SharedString, SharedString) = (label.into(), summary.into());
            let label = div().font_weight(FontWeight::MEDIUM).child(label);
            if summary.is_empty() {
                s.child(label.flex_1().min_w_0().truncate())
            } else {
                s.child(label.flex_none())
                    .child(div().flex_1().min_w_0().truncate().when(!open, |s| s.child(summary)))
            }
        })
}

/// The box around [`fold_head`] and what it opens.
pub fn fold_card(p: &Palette) -> Div {
    v_flex()
        .w_full()
        .min_w_0()
        .rounded(theme::RADIUS_ROW)
        .border_1()
        .border_color(p.hairline)
        .bg(Hsla { a: 0.45, ..p.muted })
}

// ------------------------------------------------------------------------------------------
// Numbers
// ------------------------------------------------------------------------------------------

/// A number and what it counts.
pub fn stat(
    value: impl Into<SharedString>,
    label: impl Into<SharedString>,
    size: Pixels,
    note: Option<(SharedString, Hsla)>,
    p: &Palette,
) -> Div {
    v_flex()
        .gap(px(2.))
        .child(
            div()
                .text_size(size)
                .font_weight(FontWeight::SEMIBOLD)
                .font_features(theme::tabular())
                .text_color(p.ink)
                .child(value.into()),
        )
        .child(div().text_size(theme::CAPTION).text_color(p.dim).child(label.into()))
        .children(note.map(|(text, color)| div().text_size(theme::LABEL).text_color(color).child(text)))
}

/// ‹ name ›: steps through the views of a section.
pub fn arrows(
    id: &'static str,
    label: impl Into<SharedString>,
    step: impl Fn(isize, &mut Window, &mut App) + 'static,
    p: &Palette,
) -> AnyElement {
    let step = std::rc::Rc::new(step);
    let button = |ix: usize, icon: Icon, by: isize, words: &'static str| {
        let step = step.clone();
        Button::new((id, ix))
            .icon(icon.size(px(14.)))
            .ghost()
            .small()
            .rounded(theme::RADIUS_BUTTON)
            .tooltip(words)
            .on_click(move |_, window, cx| step(by, window, cx))
    };
    h_flex()
        .flex_none()
        .gap(theme::XS)
        .child(button(0, icons::chevron_left(), -1, "Previous view"))
        .child(
            div()
                .w(px(64.))
                .text_center()
                .whitespace_nowrap()
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .child(label.into()),
        )
        .child(button(1, icons::chevron_right(), 1, "Next view"))
        .into_any_element()
}

/// One line of a ranking: a name, a bar, a value.
pub fn bar_row(
    lead: Option<AnyElement>,
    name: impl Into<SharedString>,
    value: impl Into<SharedString>,
    share: f32,
    name_width: Pixels,
    p: &Palette,
) -> Div {
    h_flex()
        .h(theme::XXL)
        .gap(theme::ICON_GAP)
        .children(lead.map(|lead| h_flex().w(px(15.)).flex_none().justify_center().child(lead)))
        .child(
            div()
                .w(name_width)
                .flex_none()
                .truncate()
                .text_size(theme::CAPTION)
                .text_color(p.ink)
                .child(name.into()),
        )
        .child(
            div().flex_1().h(px(6.)).rounded_full().bg(p.muted).child(
                div()
                    .h_full()
                    .w(relative(share.clamp(0., 1.)))
                    .rounded_full()
                    .bg(p.accent),
            ),
        )
        .child(
            div()
                .w(px(56.))
                .flex_none()
                .text_right()
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .font_features(theme::tabular())
                .child(value.into()),
        )
}

// ------------------------------------------------------------------------------------------
// Settings
// ------------------------------------------------------------------------------------------

/// Rows in one rounded card with lines between them.
pub fn card_rows(rows: Vec<AnyElement>, p: &Palette) -> Div {
    let line = p.hairline;
    v_flex()
        .w_full()
        .flex_none()
        .overflow_hidden()
        .rounded(theme::RADIUS_CARD)
        .border_1()
        .border_color(line)
        .bg(p.surface)
        .children(rows.into_iter().enumerate().map(|(ix, row)| {
            div()
                .w_full()
                .when(ix > 0, |s| s.border_t_1().border_color(line))
                .child(row)
        }))
}

/// A choice of a few words in one control.
pub fn segmented(
    id: &'static str,
    labels: Vec<SharedString>,
    selected: Option<usize>,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static,
) -> AnyElement {
    TabBar::new(id)
        .segmented()
        .small()
        .when_some(selected, |bar, ix| bar.selected_index(ix))
        .on_click(move |ix, window, cx| on_select(*ix, window, cx))
        .children(labels.into_iter().map(|label| Tab::new().label(label)))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_buttons_fit_over_the_sidebar() {
        assert!(controls_room(false) <= theme::SIDEBAR_WIDTH);
        // Without the traffic lights the first button takes their place, on the axis.
        assert_eq!(controls_start(true) + CONTROL / 2., px(LEAD_AXIS));
        assert!(controls_room(true) < controls_room(false));
    }

    #[test]
    fn everything_in_the_sidebar_starts_on_one_axis() {
        let centre = |lead: f32, edge: f32| f32::from(axis_inset(lead, edge)) + lead / 2. + edge;
        for (lead, edge) in [
            (LEAD_BOX, SIDEBAR_EDGE),
            (NAV_ICON, SIDEBAR_EDGE),
            (FOOTER_BUTTON, 0.),
            (12., 0.),
        ] {
            assert_eq!(centre(lead, edge), LEAD_AXIS);
        }
    }
}
