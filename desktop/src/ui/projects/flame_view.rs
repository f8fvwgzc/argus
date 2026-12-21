//! A flame graph on a canvas: the root on top, width by time, a click on a call makes it as wide as the
//! page. The layout is in `flame.rs`. Only the rows on the screen are painted, so a deep profile costs no
//! more than what is seen of it.

use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    AnyElement, App, Bounds, Context, EventEmitter, FontWeight, Hsla, InteractiveElement as _, IntoElement,
    MouseButton, MouseMoveEvent, ParentElement as _, Pixels, Point, Render, SharedString,
    StatefulInteractiveElement as _, Styled as _, Window, canvas, div, fill, point, px, size,
};

use super::flame::{self, Drawn, Found, Picture, Tree, What, Whose};
use super::paint::{Ink, pointer_card, text_in};
use super::profile_text::{self as text, Weights};
use crate::theme::{self, Palette};

/// Height of a call.
pub const ROW: Pixels = px(19.);
/// Narrower calls have no name on them.
const NAMED: f32 = 34.;

/// The call that fills the width is another one.
pub struct Zoomed;

pub struct FlameView {
    tree: Option<Arc<Tree>>,
    weights: Weights,
    picture: Rc<Picture>,
    width: f32,
    found: Option<Rc<Found>>,
    /// Where the canvas was painted last.
    place: Rc<Cell<Bounds<Pixels>>>,
    /// What the mouse points at.
    hover: Option<(What, Point<Pixels>)>,
}

impl EventEmitter<Zoomed> for FlameView {}

impl Default for FlameView {
    fn default() -> Self {
        Self {
            tree: None,
            weights: Weights::default(),
            picture: Rc::default(),
            width: 0.,
            found: None,
            place: Rc::new(Cell::new(Bounds::default())),
            hover: None,
        }
    }
}

impl FlameView {
    /// Shows another profile, all of it.
    pub fn show(&mut self, tree: Option<Arc<Tree>>, weights: Weights, cx: &mut Context<Self>) {
        self.tree = tree;
        self.weights = weights;
        self.found = None;
        self.lay_out(0, cx);
    }

    pub fn tree(&self) -> Option<&Arc<Tree>> {
        self.tree.as_ref()
    }

    pub fn picture(&self) -> &Picture {
        &self.picture
    }

    pub fn found(&self) -> Option<&Found> {
        self.found.as_deref()
    }

    /// The room there is. Cheap when it is the same, so call it on every render.
    pub fn set_width(&mut self, width: f32, cx: &mut Context<Self>) {
        if self.width != width {
            self.width = width;
            self.lay_out(self.picture.zoom, cx);
        }
    }

    /// Makes a call as wide as the page.
    pub fn zoom(&mut self, call: u32, cx: &mut Context<Self>) {
        if self.picture.zoom != call {
            self.lay_out(call, cx);
        }
    }

    /// Marks the functions with `text` in their name.
    pub fn find(&mut self, text: &str, cx: &mut Context<Self>) {
        self.found = self.tree.as_ref().and_then(|tree| flame::find(tree, text)).map(Rc::new);
        cx.notify();
    }

    fn lay_out(&mut self, zoom: u32, cx: &mut Context<Self>) {
        self.picture = Rc::new(match &self.tree {
            Some(tree) => flame::layout(tree, zoom, self.width),
            None => Picture::default(),
        });
        self.hover = None;
        cx.emit(Zoomed);
        cx.notify();
    }

    fn at(&self, at: Point<Pixels>) -> Option<What> {
        let at = at - self.place.get().origin;
        let row = (at.y / ROW).floor();
        (row >= 0.).then(|| self.picture.at(row as usize, at.x.as_f32()).map(|f| f.what))?
    }

    fn moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let hover = self.at(event.position).map(|what| (what, event.position));
        if hover != self.hover {
            self.hover = hover;
            cx.notify();
        }
    }

    fn clicked(&mut self, at: Point<Pixels>, cx: &mut Context<Self>) {
        match self.at(at) {
            Some(What::Call(call)) => self.zoom(call, cx),
            // Their caller, as wide as the page, gives them room.
            Some(What::Small { caller, .. }) => self.zoom(caller, cx),
            None => {}
        }
    }

    fn card_at_mouse(&self, p: &Palette) -> Option<AnyElement> {
        let (what, at) = self.hover?;
        let tree = self.tree.as_ref()?;
        let lines = match what {
            What::Call(call) => text::call_lines(tree, call, &self.weights),
            What::Small { callees, total, .. } => text::small_lines(callees, total, &self.weights),
        };
        Some(pointer_card(at, lines, p))
    }
}

impl Render for FlameView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = theme::palette(cx);
        let (place, picture) = (self.place.clone(), self.picture.clone());
        let (tree, found) = (self.tree.clone(), self.found.clone());
        let hover = self.hover.map(|(what, _)| what);
        let all: SharedString = text::all_words(&self.weights).into();
        let colors = p;
        div()
            .id("flame")
            .relative()
            .w_full()
            .h(ROW * self.picture.rows.len() as f32)
            .overflow_hidden()
            .cursor_pointer()
            .on_mouse_move(cx.listener(|this, event, _, cx| this.moved(event, cx)))
            .on_hover(cx.listener(|this, inside: &bool, _, cx| {
                if !inside && this.hover.take().is_some() {
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &gpui::MouseDownEvent, _, cx| this.clicked(event.position, cx)),
            )
            .child(
                canvas(
                    move |bounds, _, _| place.set(bounds),
                    move |bounds, (), window, cx| {
                        if let Some(tree) = tree {
                            let look = Look {
                                tree: &tree,
                                found: found.as_deref(),
                                hover,
                                all,
                                p: &colors,
                            };
                            look.paint(&picture, bounds, window, cx);
                        }
                    },
                )
                .size_full(),
            )
            .children(self.card_at_mouse(&p))
    }
}

/// What the painting of one frame needs to know.
struct Look<'a> {
    tree: &'a Tree,
    found: Option<&'a Found>,
    hover: Option<What>,
    /// On the root.
    all: SharedString,
    p: &'a Palette,
}

impl Look<'_> {
    /// Paints what of the picture is on the screen.
    fn paint(&self, picture: &Picture, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let seen = window.content_mask().bounds.intersect(&bounds);
        if seen.size.height <= Pixels::ZERO || seen.size.width <= Pixels::ZERO {
            return;
        }
        let first = ((seen.top() - bounds.top()) / ROW).floor().max(0.) as usize;
        let last = ((seen.bottom() - bounds.top()) / ROW).ceil().max(0.) as usize;
        let sides = (seen.left() - bounds.left()).as_f32()..(seen.right() - bounds.left()).as_f32();
        let over = self.tree.call(picture.zoom).depth as usize;
        for row in first..last.min(picture.rows.len()) {
            for frame in picture.between(row, sides.clone()) {
                let top = bounds.top() + ROW * row as f32;
                // A line of the page between two calls, thinner where they are narrow.
                let gap = if frame.width > 6. { 1. } else { 0.5 };
                let place = Bounds::new(
                    point(bounds.left() + px(frame.x), top),
                    size(px(frame.width - gap), ROW - px(1.)),
                );
                self.paint_frame(frame, place, row < over, window, cx);
            }
        }
    }

    fn paint_frame(
        &self,
        frame: &flame::Frame,
        place: Bounds<Pixels>,
        is_over: bool,
        window: &mut Window,
        cx: &mut App,
    ) {
        let p = self.p;
        let hovered = self.hover == Some(frame.what);
        let (color, ink, name) = match frame.what {
            What::Small { callees, .. } => {
                let name = format!("{callees} more").into();
                (if hovered { p.line_strong } else { p.muted }, p.dim, name)
            }
            What::Call(call) => {
                let function = self.tree.function(call);
                let is_found = self.found.map(|f| f.is[self.tree.call(call).function as usize]);
                let (color, ink) = self.colors(function, is_found, hovered);
                let name = if call == 0 {
                    self.all.clone()
                } else {
                    function.name.clone()
                };
                (color, ink, name)
            }
        };
        // The way to what is zoomed, quieter than what is in it.
        let faded = |color: Hsla| Hsla {
            a: color.a * if is_over { 0.5 } else { 1. },
            ..color
        };
        window.paint_quad(fill(place, faded(color)).corner_radii(px(2.)));
        if frame.width >= NAMED {
            let room = Bounds::new(
                point(place.left() + px(5.), place.top()),
                size(place.size.width - px(8.), place.size.height),
            );
            let ink = Ink {
                size: theme::LABEL,
                color: ink,
                weight: FontWeight::NORMAL,
            };
            text_in(&name, room, ink, window, cx);
        }
    }

    /// The colour of a call and of its name. `found`: there is a search, and whether it is in it.
    fn colors(&self, function: &Drawn, found: Option<bool>, hovered: bool) -> (Hsla, Hsla) {
        let p = self.p;
        if found == Some(true) {
            return (if hovered { p.accent_hover } else { p.accent }, p.on_accent);
        }
        let own = Hsla {
            a: match (hovered, found) {
                (true, _) => 0.42,
                (false, Some(_)) => 0.10,
                (false, None) => 0.24,
            },
            ..p.accent
        };
        match function.whose {
            Whose::Own => (own, p.ink),
            Whose::Library => (if hovered { p.line_strong } else { p.sidebar_active }, p.dim),
            Whose::Unknown => (if hovered { p.line_strong } else { p.muted }, p.dim),
        }
    }
}
