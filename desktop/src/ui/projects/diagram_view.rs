//! The diagram of tables on a canvas: dragged to move, scrolled to zoom. Its layout is in `diagram.rs`; what
//! is drawn is made by `tables.rs`.
//!
//! A line for a declared foreign key is solid, for a guessed one dashed; the legend says so in words, and
//! the card at the mouse shows every name in full.

use std::cell::Cell;
use std::rc::Rc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyElement, App, BorderStyle, Bounds, Context, CursorStyle, EventEmitter, FontWeight, InteractiveElement as _,
    IntoElement, MouseButton, MouseMoveEvent, ParentElement as _, PathBuilder, Pixels, Point, Render, ScrollEvent,
    SharedString, Styled as _, Window, canvas, div, point, px, quad, size,
};

use super::diagram::{self, Area, Look};
use super::paint::{Ink, pointer_card, text_in};
use crate::theme::{self, Palette};

/// Sizes of a table in the diagram, before it is zoomed.
const NARROW: f32 = 200.;
const WIDE: f32 = 260.;
const HEAD: f32 = 44.;
const ROW: f32 = 20.;
const FOOT: f32 = 8.;
/// Room around the diagram when all of it is shown.
const MARGIN: f32 = 24.;
/// Smaller texts cannot be read: a table then shows its name alone.
const SMALLEST_TEXT: f32 = 6.;
/// The size on the screen a name alone has, so that 80 tables can still be told apart.
const NAME_ALONE: f32 = 9.;
/// The mouse moved less than this between down and up: a click.
const CLICK: f32 = 4.;

/// A line of a table: a column and what it is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CardRow {
    pub name: SharedString,
    pub words: SharedString,
}

/// A table as it is drawn.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Card {
    pub name: SharedString,
    /// Under its name: how many columns, and whether it is certain.
    pub words: SharedString,
    pub rows: Vec<CardRow>,
    /// Said at the mouse.
    pub more: Vec<SharedString>,
}

impl Card {
    /// The room it takes.
    pub fn area(&self) -> Area {
        match self.rows.len() {
            0 => Area::size(NARROW, HEAD),
            rows => Area::size(WIDE, HEAD + rows as f32 * ROW + FOOT),
        }
    }
}

/// A foreign key between two of the tables, and the row of the first it starts at.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Tie {
    pub from: usize,
    pub row: Option<usize>,
    pub to: usize,
    pub guessed: bool,
}

/// What is drawn.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Drawing {
    pub cards: Vec<Card>,
    pub ties: Vec<Tie>,
    /// The table in the middle of its neighbours.
    pub middle: Option<usize>,
}

impl Drawing {
    fn areas(&self) -> Vec<Area> {
        let sizes: Vec<Area> = self.cards.iter().map(Card::area).collect();
        let lines: Vec<(usize, usize)> = self.ties.iter().map(|t| (t.from, t.to)).collect();
        match self.middle {
            Some(middle) => diagram::around(middle, &sizes, &lines),
            None => diagram::whole(&sizes, &lines),
        }
    }
}

/// A click on a table, with its name.
pub struct Picked(pub SharedString);

struct Drag {
    from: Point<Pixels>,
    last: Point<Pixels>,
}

pub struct DiagramView {
    drawing: Rc<Drawing>,
    areas: Rc<Vec<Area>>,
    /// Nothing: all of it, as large as it fits.
    look: Option<Look>,
    /// Where the canvas was painted last.
    place: Rc<Cell<Bounds<Pixels>>>,
    drag: Option<Drag>,
    /// The table at the mouse, and the mouse.
    hover: Option<(usize, Point<Pixels>)>,
}

impl EventEmitter<Picked> for DiagramView {}

impl Default for DiagramView {
    fn default() -> Self {
        Self {
            drawing: Rc::default(),
            areas: Rc::default(),
            look: None,
            place: Rc::new(Cell::new(Bounds::default())),
            drag: None,
            hover: None,
        }
    }
}

impl DiagramView {
    /// Draws something else, from its best view. The same drawing stays where the user moved it.
    pub fn show(&mut self, drawing: Drawing, cx: &mut Context<Self>) {
        if *self.drawing == drawing {
            return;
        }
        self.areas = Rc::new(drawing.areas());
        self.drawing = Rc::new(drawing);
        self.look = None;
        self.hover = None;
        cx.notify();
    }

    /// Larger (over 1) or smaller, around the middle.
    pub fn zoom(&mut self, by: f32, cx: &mut Context<Self>) {
        let size = self.place.get().size;
        self.zoom_at(by, (size.width.as_f32() / 2., size.height.as_f32() / 2.), cx);
    }

    /// All of it again.
    pub fn fit(&mut self, cx: &mut Context<Self>) {
        self.look = None;
        cx.notify();
    }

    fn zoom_at(&mut self, by: f32, at: (f32, f32), cx: &mut Context<Self>) {
        self.look = Some(self.look().zoomed(by, at));
        self.hover = None;
        cx.notify();
    }

    fn look(&self) -> Look {
        self.look.unwrap_or_else(|| fitted(&self.areas, self.place.get()))
    }

    /// A place of the window in the view.
    fn inside(&self, at: Point<Pixels>) -> (f32, f32) {
        let at = at - self.place.get().origin;
        (at.x.as_f32(), at.y.as_f32())
    }

    fn table_at(&self, at: Point<Pixels>) -> Option<usize> {
        let at = self.inside(at);
        let (x, y) = self.look().under(at.0, at.1);
        self.areas.iter().position(|a| a.holds(x, y))
    }

    fn moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if event.pressed_button == Some(MouseButton::Left) && self.drag.is_some() {
            let look = self.look();
            if let Some(drag) = &mut self.drag {
                let by = event.position - drag.last;
                drag.last = event.position;
                self.look = Some(look.moved(by.x.as_f32(), by.y.as_f32()));
                self.hover = None;
                cx.notify();
            }
            return;
        }
        let hover = self.table_at(event.position).map(|ix| (ix, event.position));
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
    }

    fn released(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        let Some(drag) = self.drag.take() else { return };
        let way = at - drag.from;
        if way.x.abs().max(way.y.abs()) < px(CLICK)
            && let Some(ix) = self.table_at(at)
        {
            cx.emit(Picked(self.drawing.cards[ix].name.clone()));
        }
        cx.notify();
    }

    fn scrolled(&mut self, event: &ScrollEvent, window: &Window, cx: &mut Context<Self>) {
        let by = event.delta.pixel_delta(window.line_height()).y.as_f32();
        if by != 0. {
            self.zoom_at((by / 240.).exp(), self.inside(event.position), cx);
        }
        cx.stop_propagation();
    }

    fn card_at_mouse(&self, p: &Palette) -> Option<AnyElement> {
        let (ix, at) = self.hover?;
        let card = self.drawing.cards.get(ix)?;
        let mut lines = vec![card.name.clone(), card.words.clone()];
        lines.extend(card.more.iter().cloned());
        Some(pointer_card(at, lines, p))
    }
}

fn fitted(areas: &[Area], place: Bounds<Pixels>) -> Look {
    let view = (place.size.width.as_f32(), place.size.height.as_f32());
    Look::fit(diagram::extent(areas), view, MARGIN)
}

impl Render for DiagramView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let place = self.place.clone();
        let (drawing, areas, look) = (self.drawing.clone(), self.areas.clone(), self.look);
        let hover = self.hover.map(|(ix, _)| ix);
        let colors = p;
        div()
            .id("diagram")
            .relative()
            .size_full()
            .overflow_hidden()
            .when(self.drag.is_some(), |s| s.cursor(CursorStyle::ClosedHand))
            .when(self.drag.is_none() && hover.is_some(), |s| s.cursor_pointer())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| {
                    let at = event.position;
                    this.drag = Some(Drag { from: at, last: at });
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|this, event, _, cx| this.moved(event, cx)))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseUpEvent, _, cx| this.released(event.position, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.drag = None;
                    cx.notify();
                }),
            )
            .on_scroll(cx.listener(|this, event, window, cx| this.scrolled(event, window, cx)))
            .child(
                canvas(
                    move |bounds, _, _| place.set(bounds),
                    move |bounds, (), window, cx| {
                        let look = look.unwrap_or_else(|| fitted(&areas, bounds));
                        paint(&drawing, &areas, (look, bounds, hover), &colors, window, cx);
                    },
                )
                .size_full(),
            )
            .children(self.card_at_mouse(&p))
    }
}

/// Paints the lines, and the tables over them; only what is inside `bounds`.
fn paint(
    drawing: &Drawing,
    areas: &[Area],
    (look, bounds, hover): (Look, Bounds<Pixels>, Option<usize>),
    p: &Palette,
    window: &mut Window,
    cx: &mut App,
) {
    let at = |x: f32, y: f32| {
        let (x, y) = look.show(x, y);
        bounds.origin + point(px(x), px(y))
    };
    let (left, top) = look.under(0., 0.);
    let seen = Area {
        x: left,
        y: top,
        width: bounds.size.width.as_f32() / look.scale,
        height: bounds.size.height.as_f32() / look.scale,
    };
    let is_of = |tie: &Tie| hover.is_some_and(|ix| ix == tie.from || ix == tie.to);
    // The lines of the table at the mouse come last, over the others.
    let mut ties: Vec<&Tie> = drawing.ties.iter().collect();
    ties.sort_by_key(|tie| is_of(tie));
    for tie in ties {
        let (from, to) = (&areas[tie.from], &areas[tie.to]);
        let out = match tie.row {
            Some(row) => from.y + HEAD + (row as f32 + 0.5) * ROW,
            None => from.y + HEAD / 2.,
        };
        let route = diagram::route(from, out, to, to.y + HEAD / 2., areas);
        let (x, y, right, bottom) = route.points().fold(
            (f32::MAX, f32::MAX, f32::MIN, f32::MIN),
            |(x, y, right, bottom), (px, py)| (x.min(px), y.min(py), right.max(px), bottom.max(py)),
        );
        let room = Area {
            x: x - 1.,
            y: y - 1.,
            width: right - x + 2.,
            height: bottom - y + 2.,
        };
        if !room.meets(&seen) {
            continue;
        }
        let (color, width) = if is_of(tie) { (p.accent, 2.) } else { (p.dim, 1.25) };
        let head = px(7. * look.scale.clamp(0.5, 1.2));
        let into = head * route.into;
        let mut line = PathBuilder::stroke(px(width));
        if tie.guessed {
            line = line.dash_array(&[px(6.), px(4.)]);
        }
        let (x, y) = route.parts[0][0];
        let mut end = at(x, y);
        line.move_to(end);
        for (ix, part) in route.parts.iter().enumerate() {
            let [_, one, two, last] = part.map(|(x, y)| at(x, y));
            end = last;
            let stop = if ix + 1 == route.parts.len() {
                last - point(into, Pixels::ZERO)
            } else {
                last
            };
            line.cubic_bezier_to(stop, one, two);
        }
        if let Ok(path) = line.build() {
            window.paint_path(path, color);
        }
        let mut arrow = PathBuilder::fill();
        arrow.move_to(end);
        arrow.line_to(end - point(into, head * 0.55));
        arrow.line_to(end - point(into, head * -0.55));
        arrow.close();
        if let Ok(path) = arrow.build() {
            window.paint_path(path, color);
        }
    }
    for (ix, (card, area)) in drawing.cards.iter().zip(areas).enumerate() {
        if area.meets(&seen) {
            let place = Bounds::new(
                at(area.x, area.y),
                size(px(area.width * look.scale), px(area.height * look.scale)),
            );
            let marked = hover == Some(ix) || drawing.middle == Some(ix);
            paint_card(card, place, (look.scale, marked), p, window, cx);
        }
    }
}

fn paint_card(
    card: &Card,
    place: Bounds<Pixels>,
    (scale, marked): (f32, bool),
    p: &Palette,
    window: &mut Window,
    cx: &mut App,
) {
    let border = if marked { p.accent } else { p.line_strong };
    let corner = theme::RADIUS_ROW * scale;
    window.paint_quad(quad(place, corner, p.surface, px(1.), border, BorderStyle::Solid));
    let ink = |size: Pixels, color, weight| Ink {
        size: size * scale,
        color,
        weight,
    };
    let quiet = ink(theme::LABEL, p.dim, FontWeight::NORMAL);
    let mut name = ink(theme::MESSAGE, p.ink, FontWeight::SEMIBOLD);
    if quiet.size.as_f32() < SMALLEST_TEXT {
        let size = name_alone(name.size.as_f32(), place.size.height.as_f32());
        if size >= SMALLEST_TEXT {
            name.size = px(size);
            text_in(&card.name, place.inset(px(1. + NAME_ALONE / 3.)), name, window, cx);
        }
        return;
    }
    let inset = theme::MD * scale;
    let width = place.size.width - inset * 2.;
    let line = |y: f32, height: f32, left: Pixels, width: Pixels| {
        Bounds::new(
            place.origin + point(inset + left, px(y * scale)),
            size(width, px(height * scale)),
        )
    };
    text_in(&card.name, line(6., 18., Pixels::ZERO, width), name, window, cx);
    text_in(&card.words, line(24., 15., Pixels::ZERO, width), quiet, window, cx);
    if card.rows.is_empty() {
        return;
    }
    // Between the two sides of the border, not over them.
    let under = Bounds::new(
        place.origin + point(px(1.), px((HEAD - 1.) * scale)),
        size(place.size.width - px(2.), px(1.)),
    );
    window.paint_quad(gpui::fill(under, p.hairline));
    let text = ink(theme::CAPTION, p.ink, FontWeight::NORMAL);
    for (ix, row) in card.rows.iter().enumerate() {
        let y = HEAD + ix as f32 * ROW;
        let name = text_in(&row.name, line(y, ROW, Pixels::ZERO, width * 0.62), text, window, cx);
        let left = name + theme::SM * scale;
        text_in(&row.words, line(y, ROW, left, width - left), quiet, window, cx);
    }
}

/// How large a name alone is drawn in a table of this height: not smaller than can be read, but never
/// higher than the table.
fn name_alone(zoomed: f32, height: f32) -> f32 {
    zoomed.max(NAME_ALONE).min(height * 0.75)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(name: &str, rows: usize) -> Card {
        Card {
            name: name.to_string().into(),
            rows: vec![CardRow::default(); rows],
            ..Card::default()
        }
    }

    #[test]
    fn a_table_is_as_high_as_its_rows() {
        assert_eq!(card("orders", 0).area(), Area::size(200., 44.));
        assert_eq!(card("orders", 3).area(), Area::size(260., 112.));
    }

    #[test]
    fn a_name_alone_stays_readable_until_its_table_is_too_low() {
        assert_eq!(name_alone(4.8, 16.), 9.);
        assert_eq!(name_alone(10., 16.), 10.);
        assert_eq!(name_alone(2.6, 8.), 6.);
        assert!(name_alone(2., 6.) < SMALLEST_TEXT);
    }

    #[test]
    fn neighbours_stand_around_the_middle_and_all_tables_by_their_lines() {
        let tie = |from, to| Tie {
            from,
            row: None,
            to,
            guessed: false,
        };
        let mut drawing = Drawing {
            cards: vec![card("orders", 2), card("lines", 1), card("customers", 1)],
            ties: vec![tie(1, 0), tie(0, 2)],
            middle: Some(0),
        };
        let around = drawing.areas();
        assert!(around[1].right() < around[0].x && around[0].right() < around[2].x);
        drawing.middle = None;
        let whole = drawing.areas();
        assert!(whole[1].right() < whole[0].x && whole[0].right() < whole[2].x);
    }
}
