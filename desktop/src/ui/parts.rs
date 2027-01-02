//! The building blocks every page is made of: sidebar rows, the page header, list rows, the
//! header over what is read, badges, cards, statistics (DESIGN.md section 2).
//!
//! Layout, sizes and behaviour follow Wake (<https://github.com/iAmCorey/Wake>, MIT, see
//! `THIRD_PARTY_NOTICES.md`). Columns are told apart by a slim light line, rows by a soft filled
//! round background when selected, the groups of the sidebar by a line from edge to edge and a
//! small quiet name. The icons of the rail stand in the middle of it, one in each 48 px, which is
//! also the height of every bar; everything in the sidebar next to it starts on one axis, as far
//! from the sidebar's left edge.
//!
//! Two shapes are set here once for every page: a chip ([`chip_box`], with [`dot`]) and a button
//! in the head of a page ([`head_button`]).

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
use gpui_component::{Icon, IconName, Sizable as _, Size, h_flex, v_flex};

use super::icons;
use crate::app::app_state;
use crate::state::Place;
use crate::theme::{self, Palette, StatusTone};

/// Margin of the sidebar's rows.
pub const SIDEBAR_EDGE: f32 = 8.;
/// The axis of the sidebar, from its left edge: the centre of the icons of its rows.
const LEAD_AXIS: f32 = 24.;
/// Width of the icon slot of a row.
const LEAD_BOX: f32 = 16.;
/// Icons of rows and group heads.
const NAV_ICON: f32 = 16.;
/// A row that lies in another one starts this much further in, at the words of that one.
const SUB_INDENT: f32 = 16.;
/// The row with the name of a group of the sidebar, under its line.
const GROUP_HEAD: f32 = 28.;
/// A button of the rail, in the middle of a square as wide as the rail, and its icon.
const RAIL_BUTTON: f32 = 36.;
const RAIL_ICON: f32 = 20.;
/// A full page's margin, and a list column's.
pub const PAGE_INSET: Pixels = theme::XXL;
pub const LIST_INSET: Pixels = theme::LG;
/// The icon before the words of a button in the head of a page.
const HEAD_ICON: f32 = 13.;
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

/// What a name means exactly, for the few that need it: a small sign behind the name, with the
/// words in its tooltip. A page itself does not explain its controls.
pub fn about(id: impl Into<ElementId>, words: impl AsRef<str>, p: &Palette) -> AnyElement {
    div()
        .id(id)
        .flex_none()
        .child(Icon::new(IconName::Info).size(px(14.)).text_color(p.icon))
        .tooltip(tip(super::widgets::folded(words.as_ref())))
        .into_any_element()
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

/// The three buttons of macOS (close, minimize, full screen), from the left edge of the window.
/// The app sets where they begin ([`LIGHTS`]); 60 px is how wide macOS 26 draws them, and older
/// ones draw them narrower. They stand over the rail and the sidebar, on the line of the head of
/// the content.
pub const LIGHTS: (f32, f32) = (10., 17.);
const LIGHTS_WIDTH: f32 = 60.;
/// What is kept free for them over the rail and the sidebar. With the margin of 8 px over the first
/// row, the rows begin where the head of the content ends.
const LIGHTS_ROOM: Pixels = px(40.);
/// The button that hides the sidebar, and the room around its icon.
const CONTROL: Pixels = px(28.);
const CONTROL_PAD: Pixels = px(6.);

/// Where the first words or button of the top row may begin, from the left edge of the window:
/// beside the buttons of macOS. In full screen there are none, and nothing is kept free.
fn lights_end(fullscreen: bool) -> Pixels {
    match fullscreen {
        true => Pixels::ZERO,
        false => px(LIGHTS.0 + LIGHTS_WIDTH) + theme::MD,
    }
}

/// The room before something in the top row that would begin at `start`.
fn beside_lights(start: Pixels, fullscreen: bool) -> Pixels {
    (lights_end(fullscreen) - start).max(Pixels::ZERO)
}

/// What stands first in the top row of the content, before the words that say where one is: the
/// button that hides and shows the sidebar, and a slim line. Nothing in a row under another head.
#[derive(IntoElement)]
struct Corner {
    of: HeadOf,
    inset: Pixels,
    /// The gap of the row this is in.
    gap: Pixels,
}

/// Whose top row a [`Corner`] is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeadOf {
    /// The head of a project ([`project_strip`]), which stands over the list and the page.
    Project,
    /// A page.
    Page,
}

/// The header at the top of the content. Under the head of a project nothing else is there.
fn is_first(of: HeadOf, place: &Place) -> bool {
    (of == HeadOf::Project) == place.has_project_head()
}

impl RenderOnce for Corner {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = app_state(cx);
        let (hidden, first) = {
            let s = state.read(cx);
            (s.prefs.sidebar_hidden, is_first(self.of, &s.place))
        };
        if !first {
            return div().flex_none().mr(-self.gap).into_any_element();
        }
        let p = theme::palette(cx);
        // The icon, not the room around it, stands on the margin of the page.
        let start = left_width(hidden) + self.inset - CONTROL_PAD;
        let words = format!("{} the sidebar (⌘B)", if hidden { "Show" } else { "Hide" });
        h_flex()
            .flex_none()
            .ml(beside_lights(start, window.is_fullscreen()) - CONTROL_PAD)
            .gap(theme::SM)
            .child(
                icon_button("window-sidebar", icons::panel_left(), words)
                    .size(CONTROL)
                    .on_click(move |_, _, cx| state.update(cx, |s, cx| s.toggle_sidebar(cx))),
            )
            .child(
                div()
                    .flex_none()
                    .w(px(1.))
                    .h(px(16.))
                    .mr(theme::MD - self.gap)
                    .bg(p.line_strong),
            )
            .into_any_element()
    }
}

/// [`Corner`] at the start of the bar over the details of an issue, whose first button has room of
/// its own around its words.
pub fn details_corner(gap: Pixels) -> impl IntoElement {
    let corner = Corner {
        of: HeadOf::Page,
        inset: PAGE_INSET,
        gap,
    };
    div().flex_none().mr(-theme::SM).child(corner)
}

/// Everything left of the page and its list: the rail, and the sidebar unless it is hidden. The
/// one place that knows it; every computed width of a page starts from here.
pub fn sidebar_width(cx: &App) -> Pixels {
    left_width(app_state(cx).read(cx).prefs.sidebar_hidden)
}

/// The rail, and the sidebar unless it is hidden.
fn left_width(sidebar_hidden: bool) -> Pixels {
    if sidebar_hidden {
        theme::RAIL_WIDTH
    } else {
        theme::RAIL_WIDTH + theme::SIDEBAR_WIDTH
    }
}

/// The room of the buttons of macOS at the top of the rail and of the sidebar: nothing but them,
/// without a line or a name, and the window moves by it. In full screen there are no buttons and
/// no room: both begin at the top.
pub fn lights_room(window: &Window) -> Option<Div> {
    (!window.is_fullscreen()).then(|| moves_window(div()).flex_none().w_full().h(LIGHTS_ROOM))
}

/// The line between the rail and what is beside it. The buttons of macOS are wider than the rail:
/// it begins under them, on the line under the head of the content.
pub fn rail_line(window: &Window, p: &Palette) -> Div {
    div()
        .absolute()
        .right_0()
        .bottom_0()
        .top(if window.is_fullscreen() {
            Pixels::ZERO
        } else {
            theme::TITLEBAR
        })
        .w(px(1.))
        .bg(p.sidebar_line)
}

// ------------------------------------------------------------------------------------------
// Sidebar
// ------------------------------------------------------------------------------------------

/// A row of the sidebar.
pub struct SidebarRow {
    pub icon: Icon,
    pub label: SharedString,
    pub active: bool,
    /// The chosen row lies in this one.
    pub holds: bool,
    /// How deep it lies in the row over it: 0 for a row of its own, 1 for what is in that one.
    pub depth: u8,
    /// The number behind the label.
    pub count: Option<i64>,
    /// A dot or a word before the number.
    pub mark: Option<AnyElement>,
    /// A quiet sentence under the label, as long as it is: why something waits.
    pub note: Option<SharedString>,
    /// A button at the end, with a click of its own.
    pub menu: Option<AnyElement>,
}

impl SidebarRow {
    pub fn new(icon: Icon, label: impl Into<SharedString>, active: bool) -> Self {
        Self {
            icon,
            label: label.into(),
            active,
            holds: false,
            depth: 0,
            count: None,
            mark: None,
            note: None,
            menu: None,
        }
    }

    /// The chosen row lies in this one: its name stands out, and it is not the chosen one.
    pub fn holds(mut self, holds: bool) -> Self {
        self.holds = holds;
        self
    }

    pub fn menu(mut self, menu: Option<AnyElement>) -> Self {
        self.menu = menu;
        self
    }

    /// A row that lies in the one over it.
    pub fn depth(mut self, depth: u8) -> Self {
        self.depth = depth;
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

    pub fn note(mut self, note: impl Into<SharedString>) -> Self {
        self.note = Some(note.into());
        self
    }

    /// The row; add `on_click` and a tooltip.
    pub fn build(self, id: impl Into<ElementId>, p: &Palette) -> Stateful<Div> {
        let Self {
            icon,
            label,
            active,
            holds,
            depth,
            count,
            mark,
            note,
            menu,
        } = self;
        let (fill, hover) = (
            p.sidebar_active,
            Hsla {
                a: 0.55,
                ..p.sidebar_active
            },
        );
        let inset = axis_inset(LEAD_BOX, SIDEBAR_EDGE) + px(f32::from(depth) * SUB_INDENT);
        let inner = depth > 0;
        let line = h_flex()
            .h(px(if inner { 28. } else { 32. }))
            .flex_none()
            .w_full()
            .gap(theme::SM)
            .child(h_flex().flex_none().w(px(LEAD_BOX)).justify_center().child(
                icon.size(px(if inner { 14. } else { NAV_ICON })).text_color(if active {
                    p.sidebar_active_ink
                } else {
                    p.icon
                }),
            ))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(if inner { theme::CAPTION } else { theme::MESSAGE })
                    .when(active || holds, |s| s.font_weight(FontWeight::MEDIUM))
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
            // A click on it is not one on the row.
            .children(menu.map(|menu| div().flex_none().mr(px(-4.)).occlude().child(menu)));
        v_flex()
            .id(id)
            .flex_none()
            .w_full()
            .pl(inset)
            .pr(px(SIDEBAR_EDGE))
            .rounded(theme::RADIUS_ROW)
            .cursor_pointer()
            .when(active, |s| s.bg(fill).text_color(p.sidebar_active_ink))
            .when(!active, |s| {
                s.text_color(p.sidebar_ink)
                    .hover(move |s| s.bg(hover))
                    .active(move |s| s.bg(fill))
            })
            .child(line)
            .children(note.map(|note| {
                // Under the label, not under the icon.
                div()
                    .w_full()
                    .pl(px(LEAD_BOX) + theme::SM)
                    .pb(theme::SM)
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .child(note)
            }))
    }
}

/// The line over a group of the sidebar: 1 px from the sidebar's left edge to its right one, out
/// of the margin its rows keep, with a little room over and under it.
fn group_line(p: &Palette) -> Div {
    div()
        .flex_none()
        .h(px(1.))
        .mx(px(-SIDEBAR_EDGE))
        .mt(theme::MD)
        .mb(theme::SM)
        .bg(p.sidebar_line)
}

/// The row with the small quiet name of a group.
fn group_name(label: SharedString, lead_inset: Pixels, p: &Palette) -> Div {
    h_flex()
        .flex_none()
        .h(px(GROUP_HEAD))
        .pl(lead_inset)
        .pr(px(SIDEBAR_EDGE))
        .gap(theme::ICON_GAP)
        .text_size(theme::LABEL)
        .font_weight(FontWeight::MEDIUM)
        .text_color(p.dim)
        .child(div().flex_1().min_w_0().truncate().child(label))
}

/// The head of a group of rows: the line that divides it from what is over it (the `first` has
/// nothing over it), then its small quiet name, which starts where the icons of its rows do.
pub fn group_label(label: impl Into<SharedString>, first: bool, p: &Palette) -> Div {
    let inset = axis_inset(LEAD_BOX, SIDEBAR_EDGE) + px((LEAD_BOX - NAV_ICON) / 2.);
    v_flex()
        .flex_none()
        .children((!first).then(|| group_line(p)))
        .child(group_name(label.into(), inset, p))
}

/// A button of the rail: an icon, and its tooltip names it. `dot` marks work in progress, that
/// something waits, or how the engine is.
pub fn rail_button(
    id: impl Into<ElementId>,
    icon: Icon,
    active: bool,
    words: impl Into<SharedString>,
    dot: Option<AnyElement>,
    p: &Palette,
) -> Stateful<Div> {
    rail_button_saying(id, icon, active, tip(words), p)
        .children(dot.map(|dot| div().absolute().top(px(6.)).right(px(6.)).child(dot)))
}

/// The same with a tooltip that is made when it opens: for a button whose words change with
/// what a click on it did, while the mouse is still on it.
pub fn rail_button_saying(
    id: impl Into<ElementId>,
    icon: Icon,
    active: bool,
    says: impl Fn(&mut Window, &mut App) -> gpui::AnyView + 'static,
    p: &Palette,
) -> Stateful<Div> {
    let p = *p;
    h_flex()
        .id(id)
        .relative()
        .flex_none()
        .size(px(RAIL_BUTTON))
        // One button in each square of the rail.
        .my((theme::RAIL_WIDTH - px(RAIL_BUTTON)) / 2.)
        .justify_center()
        .rounded(theme::RADIUS_ROW)
        .cursor_pointer()
        .when(active, |s| s.bg(p.sidebar_active).text_color(p.ink))
        .when(!active, |s| {
            s.text_color(p.icon)
                .hover(move |s| s.bg(p.fill_hover).text_color(p.ink))
                .active(move |s| s.bg(p.fill_active).text_color(p.ink))
        })
        .tooltip(says)
        .child(icon.size(px(RAIL_ICON)))
}

/// Left padding of the status line at the sidebar's foot, whose lead is 12 px wide.
pub fn status_inset() -> Pixels {
    axis_inset(12., 0.)
}

// ------------------------------------------------------------------------------------------
// Headers
// ------------------------------------------------------------------------------------------

/// Lets the window be moved by an element at its top, as by a title bar. A button in it that took
/// the press keeps it.
pub fn moves_window(element: Div) -> Div {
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

/// The first row of a list beside a page: how many there are, or what of them is shown, and its
/// buttons. The head of the project over it says whose they are and what they are.
pub fn list_header(words: impl Into<SharedString>, actions: Vec<AnyElement>, p: &Palette) -> Div {
    h_flex()
        .w_full()
        .flex_none()
        .h(theme::TITLEBAR)
        .pl(LIST_INSET)
        .pr(theme::SM)
        .gap(theme::SM)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(theme::CAPTION)
                .text_color(p.dim)
                .font_features(theme::tabular())
                .child(words.into()),
        )
        .child(h_flex().flex_none().gap(theme::XS).children(actions))
}

/// The head of a full page, one bar: the place in words, what the page counts (`facts`, may be
/// empty) and its buttons. What the page is for is not said.
pub fn page_header(
    title: impl Into<SharedString>,
    facts: impl Into<SharedString>,
    actions: Vec<AnyElement>,
    inset: Pixels,
    p: &Palette,
) -> Div {
    let facts: SharedString = facts.into();
    page_strip(title, inset, p)
        .when(!facts.is_empty(), |s| {
            s.child(
                div()
                    .min_w_0()
                    .truncate()
                    .mr(theme::SM)
                    .text_size(theme::LABEL)
                    .text_color(p.dim)
                    .font_features(theme::tabular())
                    .child(facts),
            )
        })
        .child(h_flex().flex_none().gap(theme::XS).children(actions))
}

/// The head of a page that lies over the whole window, the rail too: its title stands beside the
/// three buttons of macOS.
pub fn cover_header(title: impl Into<SharedString>, actions: Vec<AnyElement>, window: &Window, p: &Palette) -> Div {
    moves_window(h_flex())
        .w_full()
        .flex_none()
        .h(theme::TITLEBAR)
        .pl(PAGE_INSET + beside_lights(PAGE_INSET, window.is_fullscreen()))
        .pr(PAGE_INSET)
        .gap(theme::SM)
        .border_b_1()
        .border_color(p.hairline)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(theme::BODY)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(p.ink)
                .child(title.into()),
        )
        .child(h_flex().flex_none().gap(theme::XS).children(actions))
}

/// The strip of the content alone, with the place in words (the name of the rail's icon, then
/// `place`): for a full page that draws its own head under it. The same strip [`page_header`] is.
pub fn page_strip(place: impl Into<SharedString>, inset: Pixels, p: &Palette) -> Div {
    moves_window(h_flex())
        .w_full()
        .flex_none()
        .h(theme::TITLEBAR)
        .px(inset)
        .gap(theme::ICON_GAP)
        .bg(theme::gradient(180., p.page_grad))
        .border_b_1()
        .border_color(p.hairline)
        .child(Corner {
            of: HeadOf::Page,
            inset,
            gap: theme::ICON_GAP,
        })
        .child(Crumb {
            title: place.into(),
            dim: p.dim,
            ink: p.ink,
        })
}

/// The strip at the top of the list column of Chats: `control` picks the kind that is listed under
/// it. As high as the strip over what is read, so the two end on one line.
pub fn list_strip(control: AnyElement, p: &Palette) -> Div {
    h_flex()
        .w_full()
        .flex_none()
        .h(theme::TITLEBAR)
        .px(LIST_INSET)
        .border_b_1()
        .border_color(p.hairline)
        .child(control)
}

/// The row at the top of a page under the head of a project: what of it is shown, and its
/// buttons. As high as the strip over every other page, and on the same line.
pub fn tab_strip(p: &Palette) -> Div {
    h_flex()
        .w_full()
        .flex_none()
        .h(theme::TITLEBAR)
        .px(PAGE_INSET)
        .gap(theme::SM)
        .border_b_1()
        .border_color(p.hairline)
}

/// The first row of the head of a project, over the list and the page: as high as the strip over
/// the sidebar, and the window moves by it.
pub fn project_strip(p: &Palette) -> Div {
    moves_window(h_flex())
        .w_full()
        .flex_none()
        .h(theme::TITLEBAR)
        .px(PAGE_INSET)
        .gap(theme::SM)
        .bg(p.window)
        .child(Corner {
            of: HeadOf::Project,
            inset: PAGE_INSET,
            gap: theme::SM,
        })
}

/// Where a full page is, in words, in the strip over it: the name of its icon of the rail, then
/// its own. A page that is called like its icon (the Dashboard's first page) is named once.
#[derive(IntoElement)]
struct Crumb {
    title: SharedString,
    dim: Hsla,
    ink: Hsla,
}

impl RenderOnce for Crumb {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let rail = app_state(cx).read(cx).place.section.rail().label();
        let twice = self.title.as_ref() == rail;
        h_flex()
            .flex_1()
            .min_w_0()
            .gap(theme::ICON_GAP)
            .text_size(theme::CAPTION)
            .text_color(self.dim)
            .when(!twice, |this| {
                this.child(div().flex_none().child(rail))
                    .child(div().flex_none().child("/"))
            })
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(self.ink)
                    .child(self.title),
            )
    }
}

/// A button with words in the head of a page: [`theme::BUTTON`] high, with the one radius of
/// buttons. Every head makes its buttons here, so their size is set in one place; add the label,
/// the icon, the kind (`.primary()`, `.ghost()`, none for the quiet grey one) and the click.
pub fn head_button(id: impl Into<ElementId>) -> Button {
    Button::new(id)
        .small()
        .h(theme::BUTTON)
        .px(px(10.))
        .rounded(theme::RADIUS_BUTTON)
}

/// The icon of a [`head_button`], at the one size such an icon has.
pub fn head_icon(icon: Icon) -> Icon {
    icon.size(px(HEAD_ICON))
}

/// A quiet icon button of a header: a square as high as [`head_button`].
pub fn icon_button(id: impl Into<ElementId>, icon: Icon, words: impl Into<SharedString>) -> Button {
    Button::new(id)
        .icon(icon)
        .ghost()
        // The icon is three quarters of the button's size.
        .with_size(Size::Size(px(20.)))
        .size(theme::BUTTON)
        .rounded(theme::RADIUS_BUTTON)
        .tooltip(words.into())
}

/// A quiet icon button in a row, a table, a field or a message box: [`theme::BUTTON_SMALL`]
/// square, the least for a click, with its words as a tooltip. In the head of a page it is
/// [`icon_button`]; in a table whose text is 12 px, `overlay::ButtonHeights::dense_icon`.
pub fn row_button(id: impl Into<ElementId>, icon: Icon, words: impl Into<SharedString>) -> Button {
    Button::new(id)
        .icon(icon)
        .ghost()
        .small()
        .size(theme::BUTTON_SMALL)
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
            .pb(theme::SM)
            .border_b_1()
            .border_color(p.hairline)
            // The strip of the header: a soft ground that ends on a line.
            .child(
                moves_window(h_flex())
                    .w_full()
                    .h(theme::TITLEBAR)
                    .px(theme::XXL)
                    .gap(theme::MD)
                    .bg(theme::gradient(180., p.page_grad))
                    .border_b_1()
                    .border_color(p.hairline)
                    .child(Corner {
                        of: HeadOf::Page,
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
                    .px(theme::XXL)
                    .py(theme::SM)
                    .child(title),
            )
            .when(!meta.is_empty(), |s| {
                s.child(
                    v_flex()
                        .w_full()
                        .min_w_0()
                        .px(theme::XXL)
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

/// The one shape of a chip: [`theme::CHIP`] high, radius [`theme::RADIUS_BADGE`], small medium
/// words on one line. A badge, a pill, the chip of a status and a filter are all made of it; what
/// differs is the ground, the border and the colour of the words.
pub fn chip_box() -> Div {
    h_flex()
        .max_w_full()
        .h(theme::CHIP)
        .px(theme::ICON_GAP)
        .gap(px(5.))
        .rounded(theme::RADIUS_BADGE)
        .text_size(theme::LABEL)
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
}

/// The words of a chip: cut when the chip has no room for them.
fn chip_words(text: SharedString) -> Div {
    div().min_w_0().truncate().child(text)
}

/// The one dot that says a state or a status: [`theme::DOT`] across.
pub fn dot(color: Hsla) -> Div {
    div().flex_none().size(theme::DOT).rounded_full().bg(color)
}

/// The chip of a status: outlined, with its dot and its words in the colour of the status.
pub fn status_chip(tone: StatusTone, words: impl Into<SharedString>, p: &Palette) -> Div {
    chip_box()
        .flex_none()
        .border_1()
        .border_color(p.hairline)
        .text_color(tone.text)
        .font_features(theme::tabular())
        .child(dot(tone.dot))
        .child(chip_words(words.into()))
}

/// A filled, quiet badge: a project, a branch. Counts are plain numbers.
pub fn badge(text: impl Into<SharedString>, p: &Palette) -> AnyElement {
    chip_box()
        .min_w_0()
        .bg(p.muted)
        .text_color(p.dim)
        .child(chip_words(text.into()))
        .into_any_element()
}

/// A badge that is only an outline: a model, a client, a source.
pub fn outline_badge(text: impl Into<SharedString>, color: Hsla) -> AnyElement {
    chip_box()
        .min_w_0()
        .border_1()
        .border_color(color)
        .text_color(color)
        .child(chip_words(text.into()))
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
                icons::dense::chevron_down()
            } else {
                icons::dense::chevron_right()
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

/// ‹ name ›: steps through the views of a card, in the card's head. A card is content of a page,
/// so the two buttons are those of a row ([`row_button`]).
pub fn arrows(
    id: &'static str,
    label: impl Into<SharedString>,
    step: impl Fn(isize, &mut Window, &mut App) + 'static,
    p: &Palette,
) -> AnyElement {
    let step = std::rc::Rc::new(step);
    let button = |ix: usize, icon: Icon, by: isize, words: &'static str| {
        let step = step.clone();
        row_button((id, ix), icon, words).on_click(move |_, window, cx| step(by, window, cx))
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
    fn the_buttons_of_the_window_stand_beside_those_of_macos() {
        // Those of macOS are 14 px high on macOS 26: in the middle of the strip.
        assert_eq!(LIGHTS.1 + 14. / 2., f32::from(theme::TITLEBAR) / 2.);
        assert_eq!(lights_end(false), px(82.));
        // The rows of the rail and of the sidebar begin under them, where the head of the content
        // ends.
        assert!(LIGHTS_ROOM >= px(LIGHTS.1 + 14. + 8.));
        assert_eq!(LIGHTS_ROOM + theme::SM, theme::TITLEBAR);
        // What is first in the content begins beside them while the sidebar is hidden. Else
        // nothing is moved.
        assert_eq!(left_width(true), theme::RAIL_WIDTH);
        let hidden = left_width(true) + PAGE_INSET - CONTROL_PAD;
        assert_eq!(hidden + beside_lights(hidden, false), lights_end(false));
        assert_eq!(beside_lights(left_width(false) + PAGE_INSET, false), Pixels::ZERO);
        // In full screen there are none, and nothing keeps their room free.
        assert_eq!(beside_lights(hidden, true), Pixels::ZERO);
        assert_eq!(beside_lights(theme::RAIL_WIDTH, true), Pixels::ZERO);
        assert_eq!(left_width(false), theme::RAIL_WIDTH + theme::SIDEBAR_WIDTH);
        // The page in the smallest window is what the rail and the sidebar leave.
        let page = theme::WINDOW_MIN.0 - left_width(false).as_f32() - 2. * PAGE_INSET.as_f32();
        assert_eq!(page, theme::PAGE_MIN);
    }

    #[test]
    fn everything_in_the_sidebar_starts_on_one_axis() {
        let centre = |lead: f32, edge: f32| f32::from(axis_inset(lead, edge)) + lead / 2. + edge;
        for (lead, edge) in [(LEAD_BOX, SIDEBAR_EDGE), (NAV_ICON, SIDEBAR_EDGE), (12., 0.)] {
            assert_eq!(centre(lead, edge), LEAD_AXIS);
        }
        // A button of the rail stands in the middle of a square that is as high as a bar.
        const { assert!(RAIL_ICON < RAIL_BUTTON && RAIL_BUTTON < 48.) };
        assert_eq!(theme::RAIL_WIDTH, theme::TITLEBAR);
    }

    #[test]
    fn a_chip_a_dot_and_a_button_of_a_head_have_one_size_each() {
        // One height for chips, under the smallest button, so a chip is never taken for one.
        assert_eq!(theme::CHIP, px(22.));
        assert_eq!(theme::RADIUS_BADGE, px(6.));
        assert_eq!(theme::DOT, px(6.));
        assert!(theme::CHIP < theme::BUTTON_SMALL);
        // A button in the head of a page, with words or with an icon alone.
        assert_eq!(theme::BUTTON, px(28.));
        assert!(HEAD_ICON < theme::BUTTON.as_f32() / 2.);
        // The line of a group of the sidebar reaches both edges: it leaves the margin of the rows.
        const { assert!(SIDEBAR_EDGE > 0. && GROUP_HEAD < 32.) };
    }
}
