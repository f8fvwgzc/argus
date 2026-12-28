//! How a full page under the Dashboard icon is filled (DESIGN.md section 2, "Full pages").
//!
//! - The page starts with the numbers that matter, in one row over its whole width ([`facts`]).
//! - A card is as tall as what is in it ([`table_box`]): no card is stretched over an empty half.
//! - Only the page scrolls, never a card in it ([`sheet`]). A long table shows the rows that fit
//!   the window and a button for the rest ([`rows_that_fit`]).
//! - The columns of a table take the width there is ([`spread`], [`Fitted`]).
//! - Two cards stand next to each other when both have the room they need ([`Pair`]).

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, Div, Entity, FontWeight, Hsla, InteractiveElement as _, IntoElement, ParentElement as _, Pixels,
    SharedString, Stateful, Styled as _, Window, div, px,
};
use gpui_component::button::{Button, ButtonVariants as _};
use gpui_component::scroll::ScrollableElement as _;
use gpui_component::table::{Column, TableDelegate, TableState};
use gpui_component::{Icon, IconName, Sizable as _, h_flex, v_flex};

use super::rules::{HEADER_ROW, content_width, data_table};
use crate::theme::{self, Palette};

/// Rows a long table shows at least, however low the window is.
const LEAST_ROWS: usize = 8;
/// A table only a few rows longer than what it shows is shown whole.
const SLACK: usize = 3;
/// Height of the one line of a table without rows.
const EMPTY_ROW: Pixels = px(36.);
/// What a card and its table take from the width: two borders and [`theme::SM`] on both sides.
const TABLE_CHROME: f32 = 18.;

// ------------------------------------------------------------------------------------------
// The page
// ------------------------------------------------------------------------------------------

/// The page: its parts under each other, scrolling together. The scroll bar is in the margin.
pub fn sheet(id: &'static str, parts: impl IntoIterator<Item = AnyElement>) -> AnyElement {
    div()
        .id(id)
        .size_full()
        .overflow_y_scrollbar()
        .child(
            v_flex()
                .w_full()
                .px(theme::XXL)
                .pb(theme::XXL)
                .gap(theme::LG)
                .children(parts),
        )
        .into_any_element()
}

/// Two cards: next to each other when the page has the room both need, else under each other.
/// The width is shared by what they need, and each keeps its own height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Pair {
    page: f32,
    /// Width of the first card when they stand next to each other.
    first: Option<f32>,
}

impl Pair {
    /// Cards that need `first` and `second` px.
    pub fn new(first: f32, second: f32, window: &Window, cx: &App) -> Self {
        Self::on(content_width(window, cx), first, second)
    }

    /// Cards with a table each.
    pub fn tables<A: Fitted, B: Fitted>(window: &Window, cx: &App) -> Self {
        Self::new(needs(A::COLS), needs(B::COLS), window, cx)
    }

    fn on(page: f32, first: f32, second: f32) -> Self {
        let room = page - f32::from(theme::LG);
        Self {
            page,
            first: (first + second <= room).then(|| (room * first / (first + second)).floor()),
        }
    }

    /// They stand next to each other.
    pub fn beside(&self) -> bool {
        self.first.is_some()
    }

    /// Width of the first card.
    pub fn first(&self) -> f32 {
        self.first.unwrap_or(self.page)
    }

    /// Width of the second card.
    pub fn second(&self) -> f32 {
        self.first
            .map_or(self.page, |first| self.page - f32::from(theme::LG) - first)
    }

    pub fn show(&self, first: AnyElement, second: AnyElement) -> AnyElement {
        let Some(width) = self.first else {
            return v_flex()
                .w_full()
                .flex_none()
                .gap(theme::LG)
                .child(first)
                .child(second)
                .into_any_element();
        };
        h_flex()
            .w_full()
            .flex_none()
            .items_start()
            .gap(theme::LG)
            .child(div().flex_none().w(px(width)).child(first))
            .child(div().flex_1().min_w_0().child(second))
            .into_any_element()
    }
}

// ------------------------------------------------------------------------------------------
// Numbers
// ------------------------------------------------------------------------------------------

/// One number of [`facts`].
pub struct Fact {
    label: SharedString,
    value: SharedString,
    /// A quiet line under the number.
    note: Option<SharedString>,
    color: Option<Hsla>,
}

impl Fact {
    pub fn new(label: impl Into<SharedString>, value: impl Into<SharedString>) -> Self {
        Self {
            label: label.into(),
            value: value.into(),
            note: None,
            color: None,
        }
    }

    pub fn note(mut self, note: impl Into<SharedString>) -> Self {
        let note: SharedString = note.into();
        self.note = (!note.is_empty()).then_some(note);
        self
    }

    /// Only for a number that is good or bad in itself.
    pub fn color(mut self, color: Hsla) -> Self {
        self.color = Some(color);
        self
    }
}

/// The least width of a cell of [`facts`], so that its number is not cut: the others of the row
/// give the room. The widths are a little over those of the system font at [`theme::TITLE`]. Words
/// ask for nothing and are cut when they are too long.
fn least_width(value: &str) -> f32 {
    let digits = value.trim_start_matches(['+', '-']);
    let number = digits.starts_with(|c: char| c.is_ascii_digit()) && !digits.contains(' ');
    let glyph = |c| match c {
        '0'..='9' => 14.,
        ',' | '.' => 6.,
        _ => 20.5,
    };
    let drawn = if number { value.chars().map(glyph).sum() } else { 0. };
    drawn + f32::from(theme::LG) * 2. + 1.
}

/// The numbers of a page in one row over its whole width, divided by lines.
pub fn facts(facts: Vec<Fact>, p: &Palette) -> AnyElement {
    let line = p.hairline;
    h_flex()
        .w_full()
        .flex_none()
        .items_stretch()
        .overflow_hidden()
        .rounded(theme::RADIUS_CARD)
        .border_1()
        .border_color(line)
        .bg(p.surface)
        .children(facts.into_iter().enumerate().map(|(ix, fact)| {
            v_flex()
                .flex_1()
                .flex_basis(px(0.))
                .min_w(px(least_width(&fact.value)))
                .px(theme::LG)
                .py(px(14.))
                .gap(px(2.))
                .when(ix > 0, |s| s.border_l_1().border_color(line))
                .child(
                    div()
                        .truncate()
                        .text_size(theme::CAPTION)
                        .text_color(p.dim)
                        .child(fact.label),
                )
                .child(
                    div()
                        .truncate()
                        .text_size(theme::TITLE)
                        .font_weight(FontWeight::SEMIBOLD)
                        .font_features(theme::tabular())
                        .text_color(fact.color.unwrap_or(p.ink))
                        .child(fact.value),
                )
                .children(
                    fact.note
                        .map(|note| div().truncate().text_size(theme::LABEL).text_color(p.dim).child(note)),
                )
        }))
        .into_any_element()
}

// ------------------------------------------------------------------------------------------
// Tables
// ------------------------------------------------------------------------------------------

/// Rows of `row` px a long table shows: what fits in the window besides `taken` px of other
/// things (the headers, the numbers, the words of the card).
pub fn rows_that_fit(window: &Window, row: Pixels, taken: f32) -> usize {
    let room = f32::from(window.viewport_size().height - HEADER_ROW) - taken;
    ((room / f32::from(row)).floor().max(0.) as usize).max(LEAST_ROWS)
}

/// How much of a table is shown: the widths of its columns, and its rows.
#[derive(Debug, Default)]
pub struct Fit {
    widths: Vec<f32>,
    /// Rows a long table shows; 0 before the first [`fit`].
    most: usize,
    /// The user asked for every row.
    all: bool,
}

impl Fit {
    /// Rows shown of `len`: the delegate's `rows_count`.
    pub fn rows(&self, len: usize) -> usize {
        if self.all || self.most == 0 || len <= self.most.saturating_add(SLACK) {
            len
        } else {
            self.most
        }
    }
}

/// A table whose columns take the width there is, and whose rows are not scrolled.
pub trait Fitted: TableDelegate {
    const COLS: &'static [Col];

    fn fit(&self) -> &Fit;

    fn fit_mut(&mut self) -> &mut Fit;

    /// Every row, shown or not.
    fn total(&self) -> usize;
}

/// Fits a table to a card `card` px wide (the page, or a side of a [`Pair`]) and to `most` rows. Cheap when
/// nothing changed, so call it on every render.
pub fn fit<D: Fitted>(state: &Entity<TableState<D>>, card: f32, most: usize, cx: &mut App) {
    let widths = spread(D::COLS, card - TABLE_CHROME);
    state.update(cx, |table, cx| {
        let fit = table.delegate_mut().fit_mut();
        if fit.widths != widths || fit.most != most {
            fit.widths = widths;
            fit.most = most;
            table.refresh(cx);
        }
    });
}

/// `column` of a [`Fitted`] delegate.
pub fn column<D: Fitted>(fit: &Fit, ix: usize) -> Column {
    let col = &D::COLS[ix];
    col.build(fit.widths.get(ix).copied().unwrap_or(col.width))
}

/// The head of a card that opens and closes: an arrow, its name and a quiet hint.
pub fn fold(id: &'static str, open: bool, name: &'static str, hint: &'static str, p: &Palette) -> Stateful<Div> {
    let hover = p.hover;
    let arrow = if open {
        IconName::ChevronDown
    } else {
        IconName::ChevronRight
    };
    h_flex()
        .id(id)
        .w_full()
        .flex_none()
        .min_h(theme::TITLEBAR)
        .gap(theme::SM)
        .px(theme::LG)
        .py(theme::SM)
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(Icon::new(arrow).size(px(14.)).text_color(p.dim))
        .child(
            div()
                .flex_none()
                .text_size(theme::BODY)
                .font_weight(FontWeight::SEMIBOLD)
                .child(name),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(theme::LABEL)
                .text_color(p.dim)
                .child(hint),
        )
}

/// A cell in the middle of its row, with one line or two: the table itself puts it at the top.
pub fn middle(cell: impl IntoElement) -> AnyElement {
    h_flex().size_full().child(cell).into_any_element()
}

/// A table in a card, as tall as its rows, with the button for the rest of a long one.
pub fn table_box<D: Fitted>(id: &'static str, state: &Entity<TableState<D>>, row: Pixels, cx: &App) -> Div {
    let table = state.read(cx).delegate();
    let (shown, all) = (table.rows_count(cx), table.total());
    let height = match shown {
        0 => EMPTY_ROW,
        rows => row * rows as f32,
    };
    let toggle = state.clone();
    let words = if shown < all {
        Some(format!("Show all {}", super::widgets::n(all)))
    } else {
        table.fit().all.then(|| "Show fewer".to_string())
    };
    div()
        .w_full()
        .flex_none()
        .px(theme::SM)
        .pb(theme::XS)
        .child(div().w_full().h(HEADER_ROW + height).child(data_table(state, row)))
        .children(words.map(|words| {
            h_flex().w_full().justify_center().py(theme::XS).child(
                Button::new(id)
                    .label(words)
                    .ghost()
                    .small()
                    .rounded(theme::RADIUS_BUTTON)
                    .on_click(move |_, _, cx| {
                        toggle.update(cx, |table, cx| {
                            let fit = table.delegate_mut().fit_mut();
                            fit.all = !fit.all;
                            table.refresh(cx);
                            cx.notify();
                        })
                    }),
            )
        }))
}

/// A column of a [`Fitted`] table.
#[derive(Debug, Clone, Copy)]
pub struct Col {
    pub key: &'static str,
    pub name: &'static str,
    /// What its words need.
    pub width: f32,
    /// Its part of the width that is left; numbers take none.
    pub grow: f32,
    /// A number: right-aligned.
    pub number: bool,
}

impl Col {
    pub const fn text(key: &'static str, name: &'static str, width: f32, grow: f32) -> Self {
        Self {
            key,
            name,
            width,
            grow,
            number: false,
        }
    }

    pub const fn number(key: &'static str, name: &'static str, width: f32) -> Self {
        Self {
            key,
            name,
            width,
            grow: 0.,
            number: true,
        }
    }

    /// The column `width` px wide.
    pub fn build(&self, width: f32) -> Column {
        let column = Column::new(self.key, self.name).width(px(width));
        if self.number { column.text_right() } else { column }
    }
}

/// Width of a card whose table has `cols`, when nothing in it is cut.
fn needs(cols: &[Col]) -> f32 {
    cols.iter().map(|c| c.width).sum::<f32>() + TABLE_CHROME
}

/// The widths of `cols` in a table `width` px wide: what each needs, and the rest shared by
/// `grow`. A table that is too narrow keeps what its columns need and scrolls sideways.
pub fn spread(cols: &[Col], width: f32) -> Vec<f32> {
    let needed: f32 = cols.iter().map(|c| c.width).sum();
    let shares: f32 = cols.iter().map(|c| c.grow).sum();
    let left = (width - needed).max(0.);
    cols.iter()
        .map(|c| {
            if shares > 0. {
                c.width + (left * c.grow / shares).floor()
            } else {
                c.width
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const COLS: [Col; 3] = [
        Col::text("a", "A", 100., 2.),
        Col::number("b", "B", 80.),
        Col::text("c", "C", 120., 1.),
    ];

    #[test]
    fn columns_take_the_width_there_is() {
        assert_eq!(spread(&COLS, 600.), [300., 80., 220.]);
        // Too narrow: what the words need, and the table scrolls sideways.
        assert_eq!(spread(&COLS, 200.), [100., 80., 120.]);
        // Only numbers: nothing to stretch.
        assert_eq!(spread(&COLS[1..2], 600.), [80.]);
    }

    /// The widths are those AppKit gives for the system font at 22 px semibold with digits of one
    /// width. In the smallest window five cells share
    /// `theme::PAGE_MIN`, so each has more than 100 px for its number.
    #[test]
    fn a_number_is_not_cut_in_the_smallest_window() {
        let sides = f32::from(theme::LG) * 2. + 1.;
        for (value, drawn) in [
            ("1,204,331", 109.),
            ("12,204,331", 122.9),
            ("1.2M", 52.6),
            ("91%", 47.9),
            ("\u{2013}", 0.),
        ] {
            let room = least_width(value) - sides;
            assert!(room >= drawn && room < drawn + 12., "{value}: {room} px for {drawn}");
        }
        // Words are cut as before instead of pushing the others out.
        assert_eq!(least_width("Every session"), sides);
        let row = ["0", "31", "12", "12,204,331", "1,205"].map(least_width);
        assert!(row.iter().sum::<f32>() <= theme::PAGE_MIN - 2., "{row:?}");
    }

    #[test]
    fn two_cards_stand_side_by_side_only_when_both_fit() {
        let narrow = Pair::on(1000., 600., 500.);
        assert_eq!((narrow.first(), narrow.second()), (1000., 1000.));
        let wide = Pair::on(1500., 600., 400.);
        assert_eq!((narrow.beside(), wide.beside()), (false, true));
        assert!(wide.first() >= 600. && wide.second() >= 400.);
        assert_eq!(wide.first() + wide.second() + f32::from(theme::LG), 1500.);
    }

    #[test]
    fn a_long_table_shows_what_fits_until_all_is_asked_for() {
        let mut fit = Fit {
            most: 14,
            ..Fit::default()
        };
        assert_eq!(fit.rows(3), 3);
        assert_eq!(fit.rows(17), 17, "three more are not worth a button");
        assert_eq!(fit.rows(50), 14);
        fit.all = true;
        assert_eq!(fit.rows(50), 50);
        assert_eq!(Fit::default().rows(50), 50, "before the first layout");
        let no_limit = Fit {
            most: usize::MAX,
            ..Fit::default()
        };
        assert_eq!(no_limit.rows(50), 50);
    }
}
