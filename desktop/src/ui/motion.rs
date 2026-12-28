//! Movement between two places of a page: a card that goes up into a chip, a panel that grows
//! out of that chip and goes back into it.
//!
//! GPUI 0.3.0 cannot scale or turn a `div`, and it has no way out for an element that is taken
//! away. So a movement here is a **box** whose top, side, width, height and opacity go from one
//! rectangle to another, while what the box carries keeps its own width and is cut at the box's
//! edges; and what leaves stays in the page until its way out has ended ([`Leaving`]).
//!
//! # The pieces, and how a page uses them
//!
//! **1. Learn where things are.** A [`Seen`] holds the place an element had on the screen when it
//! was drawn last. The page keeps one per thing and wraps the element with [`watch`]:
//!
//! ```ignore
//! struct IssuePage { stage: Seen, chip: Seen, card: Seen, area: Seen, /* … */ }
//!
//! let chip = motion::watch(&self.chip, plan_chip(issue, p));       // the chip in the head
//! let card = motion::watch(&self.card, self.plan_card(issue, p, cx));
//! // The stage is the element the moving box is a child of. It must hold both ends of the way:
//! // take the root of the page.
//! motion::watch(&self.stage, v_flex().size_full().child(head).child(body).children(moving))
//! ```
//!
//! `watch` must be the last thing done to the element (it gives back another kind of element).
//! The place is written while the frame is drawn, so `seen.get()` in `render` is the place of the
//! frame before, and `None` in the first frame of a page: what needs a place comes one frame
//! later. A place that changes asks for one more frame by itself. Never watch something inside
//! what moves with the `Seen` its own way is made of: the way would follow itself.
//!
//! **2. Name the way.** A [`Route`] is the two ends and the stage, all three as `Seen` gives them
//! (places in the window):
//!
//! ```ignore
//! let up = self.chip.get().zip(self.stage.get()).map(|(chip, stage)| Route::new(card_was, chip, stage));
//! ```
//!
//! What is carried is held at the side of the box whose edge moves least ([`Pin::nearest`]);
//! `route.pin(Pin::Left)` chooses by hand. Everything that moves is a child of the stage and
//! comes after the rest of the page, so it lies on top; the stage itself must not scroll.
//!
//! **3. A card goes up into the chip: [`fly`].** At the click keep where the card is and for how
//! long it goes; while that holds, draw the card in a flying box in place of the card itself:
//!
//! ```ignore
//! // at the click on "Approve and start"
//! self.card_was = self.card.get();                 // kept: the card is not drawn there any more
//! self.going_up = Some(Leaving::start(theme::MOTION_MOVE, cx));
//! cx.notify();
//!
//! // in render
//! let flying = motion::still_leaving(&mut self.going_up, window, cx);   // false: the message box may come up
//! let moving = self.card_was.filter(|_| flying).zip(self.stage.get()).map(|(from, stage)| {
//!     let to = self.chip.get().unwrap_or(from);   // a chip that is new is unknown in its first frame
//!     motion::fly(
//!         SharedString::from(format!("issue-plan-up-{id}")),
//!         Route::new(from, to, stage),
//!         theme::MOTION_MOVE,
//!         theme::ease_move(),
//!         div(),                                   // or the look of the card, see `grow`
//!         self.plan_card(issue, p, cx),            // built WITHOUT `watch(&self.card, …)`
//!     )
//! });
//! ```
//!
//! The box is full until the last third of its way and then fades, so it is gone when it is the
//! size of the chip. It takes no clicks and lets none through.
//!
//! **4. The panel grows out of the chip and goes back: [`grow`], [`shrink`], [`rest`].** The
//! panel's place is a [`slot`] at the right of the conversation. `frame` is the look of the panel
//! (ground, border, corners, shadow) and is what moves; `content` is what stands in it:
//!
//! ```ignore
//! let route = self.chip.get().zip(self.area.get()).zip(self.stage.get())
//!     .map(|((chip, area), stage)| Route::new(chip, motion::slot(area, EDGE, WIDTH), stage));
//! let frame = || div().rounded(theme::RADIUS_CARD).bg(p.surface).border_1().border_color(p.hairline).shadow_lg().occlude();
//! let leaving = motion::still_leaving(&mut self.panel_leaving, window, cx);
//! let panel = route.and_then(|route| {
//!     let coming = SharedString::from(format!("issue-panel-{id}"));
//!     let going = SharedString::from(format!("issue-panel-back-{id}"));
//!     match (self.panel_open, self.opened_by_click, leaving) {
//!         // After the click on the chip.
//!         (true, true, _) => Some(motion::grow(coming, route, frame(), body)),
//!         // The page comes with the panel open: no way in, or it would grow each time.
//!         (true, false, _) => Some(motion::rest(coming, route, frame(), body)),
//!         (false, _, true) => Some(motion::shrink(going, route.back(), frame(), body)),
//!         (false, _, false) => None,
//!     }
//! });
//!
//! // at the click that hides it
//! self.panel_open = false;
//! self.panel_leaving = Some(Leaving::start(theme::MOTION_OUT, cx));
//! cx.notify();
//! ```
//!
//! The corners of `frame` do not cut what it carries (GPUI cuts along straight edges only): give
//! the ground to the frame and none to the content, as the panel of 0.6.0 does.
//!
//! When `grow` has arrived it is the panel at rest: as high as its content and no higher than
//! the slot, held at the stage's right edge, and it takes clicks. Keep drawing it under the same
//! id while the panel is open. On their way `grow` and `shrink` take no clicks, as `fly`.
//!
//! **5. Keeping what leaves: [`Leaving`].** GPUI draws nothing for an element that is no longer
//! in the page, so the page holds a `Leaving` from the click on and keeps drawing the thing until
//! [`still_leaving`] says no. `still_leaving` asks for the next frame with
//! `window.request_animation_frame()` while the way out lasts; call it in `render`, once per
//! frame. (A timer with `cx.notify()` would do too, but a timer may ring early and then nothing
//! asks again.) `Leaving::is_over(now)` is the plain question for a test.
//!
//! # Reduce motion
//!
//! GPUI's own `with_animation` shows the end of a one-time movement at once when the system's
//! "Reduce motion" is set, and asks for no frames: no fade is possible through it. The movements
//! here are therefore an element of their own. With "Reduce motion" nothing moves: what leaves
//! fades where it stands, what comes fades in at its place, both in [`REDUCED`] at most.
//! `Leaving::start` shortens itself the same way, so the page needs no case of its own.
//!
//! # What state is kept, and for how long
//!
//! A movement plays once per id and is remembered as long as the element is drawn in every
//! frame. Leave it out for one frame and the same id plays again. State that GPUI keeps by id
//! under what is carried (how far a list is scrolled) belongs to the id of the movement: it
//! starts anew when `grow` gives way to `shrink`. Hold a `ScrollHandle` in the page if that shows.

use std::cell::Cell;
use std::panic::Location;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, Div, Element, ElementId, GlobalElementId, InspectorElementId, InteractiveElement as _,
    IntoElement, LayoutId, ParentElement as _, Pixels, Styled as _, Window, div, point, size,
};

use crate::theme;

/// The longest a fade takes with "Reduce motion" set.
pub const REDUCED: Duration = theme::MOTION_FAST;

/// The share of its way at which something that leaves begins to fade.
const FADE_FROM: f32 = 2. / 3.;

/// The place between `from` and `to` at the share `t` of the way: `from` at 0, `to` at 1, both
/// exactly. A `t` outside 0 to 1 goes on in the same line (a spring goes a little past its
/// place); a width or height never goes below zero.
pub fn between(from: Bounds<Pixels>, to: Bounds<Pixels>, t: f32) -> Bounds<Pixels> {
    let mix = |a: Pixels, b: Pixels| a * (1. - t) + b * t;
    let length = |a: Pixels, b: Pixels| mix(a, b).max(Pixels::ZERO);
    Bounds::new(
        point(mix(from.origin.x, to.origin.x), mix(from.origin.y, to.origin.y)),
        size(
            length(from.size.width, to.size.width),
            length(from.size.height, to.size.height),
        ),
    )
}

/// The opacity of what ends in a chip, at the share `t` of its way: full until the last third,
/// then down to nothing at the end.
pub fn fade_out(t: f32) -> f32 {
    ((1. - t) / (1. - FADE_FROM)).clamp(0., 1.)
}

/// The opacity of what grows out of a chip: from nothing to full within the first third.
pub fn fade_in(t: f32) -> f32 {
    (t / (1. - FADE_FROM)).clamp(0., 1.)
}

/// The place of a floating panel in `area`: `width` wide at the right, `edge` away from the top,
/// the right and the bottom. The panel itself is as high as its content and no higher than this.
pub fn slot(area: Bounds<Pixels>, edge: Pixels, width: Pixels) -> Bounds<Pixels> {
    Bounds::new(
        point(area.right() - edge - width, area.top() + edge),
        size(width, (area.size.height - edge * 2.).max(Pixels::ZERO)),
    )
}

/// How long a movement of `length` takes: with "Reduce motion" it is a fade of [`REDUCED`] at most.
pub fn length_for(length: Duration, reduce: bool) -> Duration {
    if reduce { length.min(REDUCED) } else { length }
}

/// The share of `length` that has passed after `passed`, 0 to 1. A length of nothing is over at once.
fn share(passed: Duration, length: Duration) -> f32 {
    if length.is_zero() || passed >= length {
        return 1.;
    }
    passed.as_secs_f32() / length.as_secs_f32()
}

/// Where an element was on the screen when it was drawn last: its place in the window, borders
/// included. Cheap to clone; every clone is the same holder. See [`watch`].
#[derive(Clone, Debug, Default)]
pub struct Seen(Rc<Cell<Option<Bounds<Pixels>>>>);

impl Seen {
    pub fn new() -> Self {
        Self::default()
    }

    /// `None` until the element was drawn once.
    pub fn get(&self) -> Option<Bounds<Pixels>> {
        self.0.get()
    }

    /// Writes the place. True when it is another than before.
    pub fn note(&self, place: Bounds<Pixels>) -> bool {
        self.0.replace(Some(place)) != Some(place)
    }

    /// Forgets the place, for a thing that is no longer drawn.
    pub fn forget(&self) {
        self.0.set(None);
    }
}

/// Draws `element` as it is and writes its place into `seen` in every frame it is drawn in. A
/// place that changed asks for one more frame, so what is laid out after it is never one change
/// of the window behind.
///
/// It is a thin element around `element` that takes the same node of the layout, so it adds no
/// box and reads the place GPUI gives it before the element is drawn. Lighter to write would be
/// a `canvas` as a child that fills its parent, but that reads the place inside the border and
/// goes with the content of a parent that scrolls; `on_children_prepainted` reads the right
/// place but must stand on the parent and hands over all children by their number.
pub fn watch(seen: &Seen, element: impl IntoElement) -> impl IntoElement {
    Watched {
        seen: seen.clone(),
        element: element.into_any_element(),
    }
}

struct Watched {
    seen: Seen,
    element: AnyElement,
}

impl Element for Watched {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.element.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _layout: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        if self.seen.note(bounds) {
            window.request_animation_frame();
        }
        self.element.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _layout: &mut (),
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        self.element.paint(window, cx);
    }
}

/// The side of the moving box that what it carries is held at. The other side is where it is cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pin {
    Left,
    Right,
}

impl Pin {
    /// The side whose edge moves least between the two places, so that what is carried moves
    /// least: the right for a chip at the right of a panel's right edge. The left when both
    /// move alike.
    pub fn nearest(from: Bounds<Pixels>, to: Bounds<Pixels>) -> Pin {
        if (from.right() - to.right()).abs() < (from.left() - to.left()).abs() {
            Pin::Right
        } else {
            Pin::Left
        }
    }
}

/// A way across a page: from one place to another, inside `stage`. All three are places in the
/// window, as [`Seen`] gives them; `stage` is the element the moving box is a child of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Route {
    pub from: Bounds<Pixels>,
    pub to: Bounds<Pixels>,
    pub stage: Bounds<Pixels>,
    pub pin: Pin,
}

impl Route {
    pub fn new(from: Bounds<Pixels>, to: Bounds<Pixels>, stage: Bounds<Pixels>) -> Self {
        Self {
            from,
            to,
            stage,
            pin: Pin::nearest(from, to),
        }
    }

    /// Holds what is carried at this side, whatever the places say.
    pub fn pin(mut self, pin: Pin) -> Self {
        self.pin = pin;
        self
    }

    /// The same way in the other direction, held at the same side.
    pub fn back(self) -> Self {
        Self {
            from: self.to,
            to: self.from,
            ..self
        }
    }
}

/// What becomes of the thing at the end of its way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum End {
    /// It ends in a chip and is gone: [`fly`], [`shrink`].
    Gone,
    /// It has grown out of a chip and stays: [`grow`], [`rest`].
    Stays,
}

/// How the box is laid out in its stage in one frame.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Dress {
    top: Pixels,
    pin: Pin,
    /// From the stage's left edge for [`Pin::Left`], from its right edge for [`Pin::Right`].
    side: Pixels,
    width: Pixels,
    /// The most the box is high. It is lower when what it carries is lower.
    height: Pixels,
    /// How much wider than the box what it carries is, as a margin below zero at the side that is cut.
    pull: Pixels,
    /// The most what is carried is high while the box moves.
    tall: Pixels,
    /// `None` at rest: the box is the thing itself then and takes clicks.
    opacity: Option<f32>,
}

/// The box at the share `passed` of the time, where `t` is the share of the way the easing gives
/// for it. `None` when the thing is gone.
fn dress(route: &Route, end: End, passed: f32, t: f32, reduce: bool) -> Option<Dress> {
    let over = passed >= 1.;
    if over && end == End::Gone {
        return None;
    }
    // What is carried is as wide and as high as the thing at the large end of the way.
    let large = match end {
        End::Gone => route.from,
        End::Stays => route.to,
    };
    let (place, opacity) = match (end, over, reduce) {
        (End::Stays, true, _) => (route.to, None),
        (End::Stays, false, true) => (route.to, Some(passed.clamp(0., 1.))),
        (End::Stays, false, false) => (between(route.from, route.to, t), Some(fade_in(t))),
        (End::Gone, _, true) => (route.from, Some(1. - passed.clamp(0., 1.))),
        (End::Gone, _, false) => (between(route.from, route.to, t), Some(fade_out(t))),
    };
    Some(Dress {
        top: place.top() - route.stage.top(),
        pin: route.pin,
        side: match route.pin {
            Pin::Left => place.left() - route.stage.left(),
            Pin::Right => route.stage.right() - place.right(),
        },
        width: place.size.width,
        height: place.size.height,
        pull: (place.size.width - large.size.width).min(Pixels::ZERO),
        tall: large.size.height,
        opacity,
    })
}

/// The box of one frame: `frame` laid out by `dress`, with `content` in it at its own width.
fn dressed(frame: Div, content: AnyElement, dress: Dress) -> Div {
    let moving = dress.opacity.is_some();
    // A margin below zero makes the holder wider than the box without a word about the box's
    // border: at rest it is nothing and the holder fills the box.
    let holder = div().flex().flex_col().min_h_0();
    let holder = match dress.pin {
        Pin::Left => holder.mr(dress.pull),
        Pin::Right => holder.ml(dress.pull),
    };
    let holder = if moving {
        holder.flex_none().max_h(dress.tall)
    } else {
        holder.flex_shrink_1()
    };
    let frame = frame
        .absolute()
        .top(dress.top)
        .w(dress.width)
        .max_h(dress.height)
        .flex()
        .flex_col()
        .overflow_hidden();
    let frame = match dress.pin {
        Pin::Left => frame.left(dress.side),
        Pin::Right => frame.right(dress.side),
    };
    let frame = frame.child(holder.child(content));
    match dress.opacity {
        // On its way it takes no clicks: a sheet over all of it keeps them from what it carries
        // and from what lies under it.
        Some(opacity) => frame.opacity(opacity).child(div().absolute().inset_0().occlude()),
        None => frame,
    }
}

/// What a movement remembers under its id from frame to frame.
#[derive(Clone, Copy, Debug)]
struct Clock {
    began: Instant,
    /// It has been at its end once. From then on it stays there, whatever the clock and the
    /// length say later: [`grow`] after [`rest`] does not go back to the chip.
    over: bool,
}

impl Clock {
    /// The share of `length` that has passed at `now`, 0 to 1; 1 at once when it is shown
    /// `arrived`.
    fn passed(&mut self, now: Instant, length: Duration, arrived: bool) -> f32 {
        if !self.over && !arrived {
            let passed = share(now.saturating_duration_since(self.began), length);
            self.over = passed >= 1.;
            return passed;
        }
        self.over = true;
        1.
    }
}

/// One movement of a box, once per id. It keeps when it began under its id, as GPUI's own
/// animation does, but goes on with "Reduce motion" set (as a fade, see the head of this file).
struct Travel {
    id: ElementId,
    route: Route,
    end: End,
    length: Duration,
    way: Rc<dyn Fn(f32) -> f32>,
    /// Shown at the end of its way from the first frame on.
    arrived: bool,
    frame: Option<Div>,
    content: Option<AnyElement>,
}

impl Travel {
    fn new(
        id: impl Into<ElementId>,
        route: Route,
        end: End,
        length: Duration,
        way: impl Fn(f32) -> f32 + 'static,
        frame: Div,
        content: impl IntoElement,
    ) -> Self {
        Self {
            id: id.into(),
            route,
            end,
            length,
            way: Rc::new(way),
            arrived: false,
            frame: Some(frame),
            content: Some(content.into_any_element()),
        }
    }
}

impl Element for Travel {
    type RequestLayoutState = AnyElement;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, AnyElement) {
        let reduce = cx.reduce_motion();
        let length = length_for(self.length, reduce);
        let now = cx.background_executor().now();
        let arrived = self.arrived;
        // An element with an id is always given its place in the tree; without one it is at its end.
        let passed = id.map_or(1., |id| {
            window.with_element_state(id, |clock: Option<Clock>, window| {
                let mut clock = clock.unwrap_or(Clock {
                    began: now,
                    over: false,
                });
                let passed = clock.passed(now, length, arrived);
                if passed < 1. {
                    window.request_animation_frame();
                }
                (passed, clock)
            })
        });
        let t = if passed >= 1. { 1. } else { (self.way)(passed) };
        let mut element = match (dress(&self.route, self.end, passed, t, reduce), self.content.take()) {
            (Some(dress), Some(content)) => dressed(self.frame.take().unwrap_or_else(div), content, dress),
            // Gone: nothing is drawn and nothing takes a click.
            _ => div().absolute().size_0(),
        }
        .into_any_element();
        (element.request_layout(window, cx), element)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        element: &mut AnyElement,
        window: &mut Window,
        cx: &mut App,
    ) {
        element.prepaint(window, cx);
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        element: &mut AnyElement,
        _prepaint: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        element.paint(window, cx);
    }
}

/// Carries `content` from `route.from` to `route.to` and is gone there: a box on top of the
/// stage that gets smaller as it goes, is full until the last third of its way and then fades.
/// Once per `id`; make the id from the thing that flies, not from something a poll changes.
/// `frame` is the look of the box (`div()` for none): with a ground and a border it has an edge
/// all round while it gets smaller, without one `content` is cut bare at the far side. It takes
/// no clicks. Keep it in the page with a [`Leaving`] of the same `length`.
pub fn fly(
    id: impl Into<ElementId>,
    route: Route,
    length: Duration,
    way: impl Fn(f32) -> f32 + 'static,
    frame: Div,
    content: impl IntoElement,
) -> AnyElement {
    Travel::new(id, route, End::Gone, length, way, frame, content).into_any_element()
}

/// The panel comes out of the chip: from `route.from` (the chip) to `route.to` (its [`slot`]) in
/// [`theme::MOTION_IN`], fast at first. At the end it is the panel at rest and takes clicks:
/// `frame` at the top of the slot, as wide as the slot, as high as `content` and no higher than
/// the slot. Draw it under the same `id` for as long as the panel is open.
pub fn grow(id: impl Into<ElementId>, route: Route, frame: Div, content: impl IntoElement) -> AnyElement {
    Travel::new(
        id,
        route,
        End::Stays,
        theme::MOTION_IN,
        theme::ease_enter(),
        frame,
        content,
    )
    .into_any_element()
}

/// The panel as [`grow`] leaves it, with no way in: for a panel that is open when its page comes.
/// Under the same `id` as `grow`, so one may follow the other without a jump.
pub fn rest(id: impl Into<ElementId>, route: Route, frame: Div, content: impl IntoElement) -> AnyElement {
    let mut travel = Travel::new(
        id,
        route,
        End::Stays,
        theme::MOTION_IN,
        theme::ease_enter(),
        frame,
        content,
    );
    travel.arrived = true;
    travel.into_any_element()
}

/// The panel goes back into the chip: from `route.from` (its slot, or where it was seen) to
/// `route.to` (the chip) in [`theme::MOTION_OUT`], and is gone there. Under an id of its own,
/// not the one of [`grow`]. Keep it in the page with a [`Leaving`] of `theme::MOTION_OUT`.
pub fn shrink(id: impl Into<ElementId>, route: Route, frame: Div, content: impl IntoElement) -> AnyElement {
    Travel::new(
        id,
        route,
        End::Gone,
        theme::MOTION_OUT,
        theme::ease_leave(),
        frame,
        content,
    )
    .into_any_element()
}

/// Something is on its way out since `since` and is drawn for `length` more. The page holds it
/// from the click on and draws the thing while [`still_leaving`] says so.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Leaving {
    pub since: Instant,
    pub length: Duration,
}

impl Leaving {
    /// Leaves from now on. With "Reduce motion" set it takes [`REDUCED`] at most, as the
    /// movements of this file do.
    pub fn start(length: Duration, cx: &App) -> Self {
        Self::at(length, cx.background_executor().now(), cx.reduce_motion())
    }

    /// [`Self::start`] for a page that keeps what moves on it in a state of its own: leaves
    /// from `now` on, by the clock of [`still_leaving`]; `reduce`: "Reduce motion" is set.
    pub fn at(length: Duration, now: Instant, reduce: bool) -> Self {
        Self {
            since: now,
            length: length_for(length, reduce),
        }
    }

    /// The way out has ended at `now`: the thing need not be drawn any more.
    pub fn is_over(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.since) >= self.length
    }

    /// For how long the way out has been over at `now`; nothing while it lasts. A page that
    /// begins something when a way has ended asks this first: a way that ended long ago (the
    /// page was not drawn meanwhile) begins nothing any more.
    pub fn over_for(&self, now: Instant) -> Duration {
        now.saturating_duration_since(self.since).saturating_sub(self.length)
    }

    /// The share of its length that has passed at `now`, 0 to 1: for something the page moves
    /// itself while this lasts (a message box that comes up from the bottom edge).
    pub fn passed(&self, now: Instant) -> f32 {
        share(now.saturating_duration_since(self.since), self.length)
    }
}

/// The share of `leaving` that has passed, by the clock the movements of this file use; 1 when
/// there is none. Ask before [`still_leaving`], which empties the field at the end.
pub fn passed(leaving: &Option<Leaving>, cx: &App) -> f32 {
    let now = cx.background_executor().now();
    leaving.as_ref().map_or(1., |leaving| leaving.passed(now))
}

/// True while `leaving` holds something that is still on its way out, and then asks for the next
/// frame. When the way out has ended, or there is none, it empties `leaving` and says false.
/// Call it in `render`, once per frame, with the page's own field.
pub fn still_leaving(leaving: &mut Option<Leaving>, window: &Window, cx: &App) -> bool {
    let now = cx.background_executor().now();
    match leaving {
        Some(way_out) if !way_out.is_over(now) => {
            window.request_animation_frame();
            true
        }
        _ => {
            *leaving = None;
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::*;

    fn rect(left: f32, top: f32, width: f32, height: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(left), px(top)), size(px(width), px(height)))
    }

    /// A page 1,000 by 700 that begins 276 from the window's left edge, a card in its middle, a
    /// chip in its head at the right, and the panel's slot under the head.
    const STAGE: (f32, f32, f32, f32) = (276., 0., 1000., 700.);
    const CARD: (f32, f32, f32, f32) = (416., 200., 720., 300.);
    const CHIP: (f32, f32, f32, f32) = (1140., 10., 120., 24.);

    fn of(place: (f32, f32, f32, f32)) -> Bounds<Pixels> {
        rect(place.0, place.1, place.2, place.3)
    }

    fn area() -> Bounds<Pixels> {
        rect(276., 44., 1000., 656.)
    }

    #[test]
    fn a_way_that_is_over_says_for_how_long() {
        let since = Instant::now();
        let ms = Duration::from_millis;
        let way = Leaving::at(ms(400), since, false);
        assert_eq!((way.since, way.length), (since, ms(400)));
        assert_eq!(way.over_for(since), ms(0));
        assert_eq!(way.over_for(since + ms(399)), ms(0), "it still lasts");
        assert!(way.is_over(since + ms(400)));
        assert_eq!(way.over_for(since + ms(416)), ms(16), "a frame after its end");
        assert_eq!(way.over_for(since + Duration::from_secs(60)), ms(59_600));
        // With "Reduce motion" it is a short fade, and over sooner.
        let short = Leaving::at(ms(400), since, true);
        assert_eq!(short.length, REDUCED);
        assert_eq!(short.over_for(since + ms(400)), ms(400) - REDUCED);
    }

    #[test]
    fn the_place_between_begins_and_ends_exactly_where_it_is_told() {
        // Numbers that a sum of halves would round: the ends must still be the ends.
        let (from, to) = (rect(0.1, 0.7, 300.3, 99.9), rect(700.7, 10.1, 80.2, 22.6));
        assert_eq!(between(from, to, 0.), from);
        assert_eq!(between(from, to, 1.), to);
    }

    #[test]
    fn the_place_between_goes_in_a_straight_line() {
        let half = between(rect(100., 200., 600., 300.), rect(900., 0., 100., 20.), 0.5);
        assert_eq!(half, rect(500., 100., 350., 160.));
        let quarter = between(rect(100., 200., 600., 300.), rect(900., 0., 100., 20.), 0.25);
        assert_eq!(quarter, rect(300., 150., 475., 230.));
    }

    #[test]
    fn a_way_that_goes_past_its_end_never_gives_a_size_below_nothing() {
        let (from, to) = (rect(0., 0., 400., 300.), rect(500., 0., 10., 10.));
        let past = between(from, to, 1.1);
        assert!(
            (past.origin.x - px(550.)).abs() < px(0.01),
            "the place goes on in the same line"
        );
        assert_eq!(past.size, size(px(0.), px(0.)));
        // And before its beginning.
        assert_eq!(between(to, from, -0.1).size, size(px(0.), px(0.)));
    }

    #[test]
    fn what_ends_in_a_chip_is_full_until_the_last_third_and_then_fades_to_nothing() {
        assert_eq!(fade_out(0.), 1.);
        assert_eq!(fade_out(0.5), 1.);
        assert!((fade_out(2. / 3.) - 1.).abs() < 1e-5);
        assert!((fade_out(5. / 6.) - 0.5).abs() < 1e-5);
        assert_eq!(fade_out(1.), 0.);
        // A spring that goes past its place does not bring it back.
        assert_eq!(fade_out(1.1), 0.);
        assert_eq!(fade_out(-0.1), 1.);
    }

    #[test]
    fn what_grows_is_full_after_the_first_third() {
        assert_eq!(fade_in(0.), 0.);
        assert!((fade_in(1. / 6.) - 0.5).abs() < 1e-5);
        assert!((fade_in(1. / 3.) - 1.).abs() < 1e-5);
        assert_eq!(fade_in(0.5), 1.);
        assert_eq!(fade_in(1.), 1.);
        assert_eq!(fade_in(1.1), 1.);
        assert_eq!(fade_in(-0.1), 0.);
    }

    #[test]
    fn the_fades_never_turn_back() {
        let steps: Vec<f32> = (0..=100).map(|n| n as f32 / 100.).collect();
        assert!(steps.windows(2).all(|pair| fade_out(pair[0]) >= fade_out(pair[1])));
        assert!(steps.windows(2).all(|pair| fade_in(pair[0]) <= fade_in(pair[1])));
    }

    #[test]
    fn the_slot_is_at_the_right_of_its_area_with_an_edge_around() {
        let slot = slot(area(), px(12.), px(320.));
        assert_eq!(slot, rect(276. + 1000. - 12. - 320., 44. + 12., 320., 656. - 24.));
        // An area too low for two edges gives no height, not one below nothing.
        assert_eq!(
            super::slot(rect(0., 0., 400., 10.), px(12.), px(320.)).size.height,
            px(0.)
        );
    }

    #[test]
    fn what_is_carried_is_held_at_the_side_that_moves_least() {
        // The chip stands over the panel's right edge: the right edges are 4 apart, the left 196.
        let slot = slot(area(), px(12.), px(320.));
        assert_eq!(Pin::nearest(of(CHIP), slot), Pin::Right);
        assert_eq!(Pin::nearest(slot, of(CHIP)), Pin::Right, "the same on the way back");
        // A chip over the card's left edge.
        assert_eq!(Pin::nearest(of(CARD), rect(416., 10., 120., 24.)), Pin::Left);
        // Both move alike: the left.
        assert_eq!(Pin::nearest(of(CARD), of(CARD)), Pin::Left);
        assert_eq!(Route::new(of(CHIP), slot, of(STAGE)).pin, Pin::Right);
        assert_eq!(Route::new(of(CHIP), slot, of(STAGE)).pin(Pin::Left).pin, Pin::Left);
    }

    #[test]
    fn the_way_back_is_the_same_way_held_at_the_same_side() {
        let route = Route::new(of(CARD), of(CHIP), of(STAGE));
        let back = route.back();
        assert_eq!(
            (back.from, back.to, back.stage, back.pin),
            (route.to, route.from, route.stage, route.pin)
        );
        assert_eq!(back.back(), route);
    }

    #[test]
    fn a_card_that_flies_begins_as_the_card_and_is_gone_at_the_chip() {
        let route = Route::new(of(CARD), of(CHIP), of(STAGE)).pin(Pin::Left);
        let first = dress(&route, End::Gone, 0., 0., false).unwrap();
        // The places are counted from the stage, which begins 276 from the window's edge.
        assert_eq!((first.top, first.side), (px(200.), px(416. - 276.)));
        assert_eq!((first.width, first.height), (px(720.), px(300.)));
        assert_eq!(first.pull, px(0.), "at first the box is as wide as what it carries");
        assert_eq!(first.opacity, Some(1.), "full, and it takes no clicks");

        let half = dress(&route, End::Gone, 0.5, 0.5, false).unwrap();
        assert_eq!((half.top, half.side), (px(105.), px(778. - 276.)));
        assert_eq!((half.width, half.height), (px(420.), px(162.)));
        assert_eq!(half.pull, px(-300.), "what it carries keeps the card's 720");
        assert_eq!(half.tall, px(300.));
        assert_eq!(half.opacity, Some(1.));

        let late = dress(&route, End::Gone, 0.9, 0.9, false).unwrap();
        assert!(late.opacity.unwrap() < 0.31 && late.opacity.unwrap() > 0.29);
        assert!(late.width < px(181.) && late.width > px(179.));

        assert_eq!(dress(&route, End::Gone, 1., 1., false), None, "gone: nothing is drawn");
    }

    #[test]
    fn a_way_may_run_ahead_of_its_time() {
        // An easing that is fast at first: a tenth of the time, half of the way.
        let route = Route::new(of(CARD), of(CHIP), of(STAGE)).pin(Pin::Left);
        let early = dress(&route, End::Gone, 0.1, 0.5, false).unwrap();
        assert_eq!(early.width, px(420.));
        // Only the time says when it is over.
        assert!(dress(&route, End::Gone, 0.99, 1.02, false).is_some());
    }

    #[test]
    fn a_panel_grows_out_of_the_chip_and_rests_in_its_slot() {
        let slot = slot(area(), px(12.), px(320.));
        let route = Route::new(of(CHIP), slot, of(STAGE));
        assert_eq!(route.pin, Pin::Right);

        let first = dress(&route, End::Stays, 0., 0., false).unwrap();
        assert_eq!((first.top, first.width, first.height), (px(10.), px(120.), px(24.)));
        assert_eq!(first.side, px(1276. - 1260.), "from the stage's right edge");
        assert_eq!(
            first.pull,
            px(120. - 320.),
            "what it carries has the panel's width from the first frame on"
        );
        assert_eq!(first.tall, px(632.));
        assert_eq!(first.opacity, Some(0.));

        let soon = dress(&route, End::Stays, 0.2, 0.5, false).unwrap();
        assert_eq!(soon.opacity, Some(1.), "full after a third of the way");
        assert_eq!(soon.width, px(220.));

        let rest = dress(&route, End::Stays, 1., 1., false).unwrap();
        assert_eq!(
            (rest.top, rest.side),
            (px(56.), px(12.)),
            "the edge, from the top and from the right"
        );
        assert_eq!((rest.width, rest.height), (px(320.), px(632.)));
        assert_eq!(rest.pull, px(0.));
        assert_eq!(rest.opacity, None, "at rest it is the panel itself and takes clicks");
    }

    #[test]
    fn a_panel_at_rest_stays_at_the_right_edge_when_the_window_gets_wider() {
        // The page reads the places of the frame before. Stage and area are of the same frame, so
        // the distance from the right edge is the same whatever that frame's width was.
        let at = |width: f32| {
            let (stage, area) = (rect(276., 0., width, 700.), rect(276., 44., width, 656.));
            let route = Route::new(of(CHIP), slot(area, px(12.), px(320.)), stage);
            dress(&route.pin(Pin::Right), End::Stays, 1., 1., false).unwrap()
        };
        assert_eq!(at(1000.).side, px(12.));
        assert_eq!(at(764.).side, px(12.));
        assert_eq!(at(1000.), at(764.));
    }

    #[test]
    fn a_panel_goes_back_into_the_chip_the_way_it_came() {
        let slot = slot(area(), px(12.), px(320.));
        let route = Route::new(of(CHIP), slot, of(STAGE)).back();
        let first = dress(&route, End::Gone, 0., 0., false).unwrap();
        assert_eq!(
            (first.top, first.side, first.width, first.height),
            (px(56.), px(12.), px(320.), px(632.))
        );
        assert_eq!((first.pull, first.opacity), (px(0.), Some(1.)));
        let last = dress(&route, End::Gone, 0.99, 0.99, false).unwrap();
        assert!(last.width < px(123.) && last.opacity.unwrap() < 0.04);
        assert_eq!(last.pull, last.width - px(320.));
        assert_eq!(dress(&route, End::Gone, 1., 1., false), None);
    }

    #[test]
    fn what_is_carried_is_never_narrower_than_its_box() {
        // A way that goes past its end makes the box wider than the panel for a moment.
        let route = Route::new(of(CHIP), slot(area(), px(12.), px(320.)), of(STAGE));
        let past = dress(&route, End::Stays, 0.6, 1.1, false).unwrap();
        assert!(past.width > px(320.));
        assert_eq!(past.pull, px(0.));
    }

    #[test]
    fn with_reduce_motion_nothing_moves_and_what_leaves_fades_where_it_stands() {
        let route = Route::new(of(CARD), of(CHIP), of(STAGE)).pin(Pin::Left);
        let first = dress(&route, End::Gone, 0., 0., true).unwrap();
        for (passed, opacity) in [(0., 1.), (0.25, 0.75), (0.5, 0.5), (0.75, 0.25)] {
            // Whatever the easing says: the box is the card.
            let now = dress(&route, End::Gone, passed, 0.9, true).unwrap();
            assert_eq!(
                now,
                Dress {
                    opacity: Some(opacity),
                    ..first
                }
            );
            assert_eq!(
                (now.top, now.side, now.width, now.height),
                (px(200.), px(140.), px(720.), px(300.))
            );
        }
        assert_eq!(dress(&route, End::Gone, 1., 1., true), None);
    }

    #[test]
    fn with_reduce_motion_what_comes_fades_in_at_its_place() {
        let slot = slot(area(), px(12.), px(320.));
        let route = Route::new(of(CHIP), slot, of(STAGE));
        let rest = dress(&route, End::Stays, 1., 1., true).unwrap();
        assert_eq!(
            rest,
            dress(&route, End::Stays, 1., 1., false).unwrap(),
            "the same panel at rest"
        );
        for (passed, opacity) in [(0., 0.), (0.5, 0.5), (0.9, 0.9)] {
            let now = dress(&route, End::Stays, passed, 0.1, true).unwrap();
            assert_eq!(
                now,
                Dress {
                    opacity: Some(opacity),
                    ..rest
                }
            );
        }
    }

    #[test]
    fn reduce_motion_makes_a_movement_a_short_fade() {
        assert_eq!(length_for(theme::MOTION_MOVE, false), theme::MOTION_MOVE);
        assert_eq!(length_for(theme::MOTION_MOVE, true), REDUCED);
        assert_eq!(length_for(theme::MOTION_IN, true), REDUCED);
        assert_eq!(length_for(theme::MOTION_OUT, true), REDUCED);
        // Something shorter than the fade is not made longer.
        assert_eq!(length_for(Duration::from_millis(50), true), Duration::from_millis(50));
        assert!(REDUCED <= theme::MOTION_OUT, "no way out gets longer with it");
    }

    #[test]
    fn the_share_of_the_time_runs_from_nothing_to_one() {
        let length = Duration::from_millis(400);
        assert_eq!(share(Duration::ZERO, length), 0.);
        assert_eq!(share(Duration::from_millis(100), length), 0.25);
        assert_eq!(share(length, length), 1.);
        assert_eq!(share(Duration::from_secs(9), length), 1.);
        assert_eq!(
            share(Duration::ZERO, Duration::ZERO),
            1.,
            "a length of nothing is over at once"
        );
    }

    #[test]
    fn a_movement_plays_once_and_stays_at_its_end() {
        let began = Instant::now();
        let ms = Duration::from_millis;
        let mut clock = Clock { began, over: false };
        assert_eq!(clock.passed(began, ms(400), false), 0.);
        assert_eq!(clock.passed(began + ms(100), ms(400), false), 0.25);
        assert!(!clock.over);
        assert_eq!(clock.passed(began + ms(400), ms(400), false), 1.);
        assert!(clock.over);
        // "Reduce motion" is switched off and the length is long again: it does not play again.
        assert_eq!(clock.passed(began + ms(401), ms(4000), false), 1.);
    }

    #[test]
    fn a_panel_that_was_shown_at_rest_does_not_grow_afterwards() {
        let began = Instant::now();
        let mut clock = Clock { began, over: false };
        // `rest` in the first frame, `grow` under the same id in the next, no time in between.
        assert_eq!(clock.passed(began, theme::MOTION_IN, true), 1.);
        assert_eq!(clock.passed(began, theme::MOTION_IN, false), 1.);
        assert_eq!(
            clock.passed(began + Duration::from_millis(16), theme::MOTION_IN, false),
            1.
        );
    }

    #[test]
    fn what_leaves_is_kept_until_its_way_out_has_ended() {
        let since = Instant::now();
        let leaving = Leaving {
            since,
            length: theme::MOTION_OUT,
        };
        assert!(!leaving.is_over(since));
        assert!(!leaving.is_over(since + Duration::from_millis(149)));
        assert!(leaving.is_over(since + theme::MOTION_OUT));
        assert!(leaving.is_over(since + Duration::from_secs(5)));
        // A length of nothing is over at once.
        assert!(
            Leaving {
                since,
                length: Duration::ZERO
            }
            .is_over(since)
        );
        // A clock read before the click (two reads in one frame) is not after the end.
        let later = Leaving {
            since: since + Duration::from_millis(10),
            length: theme::MOTION_OUT,
        };
        assert!(!later.is_over(since));
    }

    #[test]
    fn the_share_of_a_way_out_that_has_passed_goes_from_nothing_to_all() {
        let since = Instant::now();
        let leaving = Leaving {
            since,
            length: Duration::from_millis(200),
        };
        assert_eq!(leaving.passed(since), 0.);
        assert!((leaving.passed(since + Duration::from_millis(50)) - 0.25).abs() < 1e-5);
        assert_eq!(leaving.passed(since + Duration::from_millis(200)), 1.);
        assert_eq!(leaving.passed(since + Duration::from_secs(9)), 1.);
        // A length of nothing has passed at once.
        let none = Leaving {
            since,
            length: Duration::ZERO,
        };
        assert_eq!(none.passed(since), 1.);
    }

    #[test]
    fn a_seen_place_is_empty_at_first_and_shared_by_its_copies() {
        let seen = Seen::new();
        assert_eq!(seen.get(), None);
        let copy = seen.clone();
        assert!(copy.note(of(CHIP)), "a first place is a change");
        assert_eq!(seen.get(), Some(of(CHIP)));
        assert!(
            !seen.note(of(CHIP)),
            "the same place again is none: no frame is asked for"
        );
        assert!(seen.note(of(CARD)));
        assert_eq!(copy.get(), Some(of(CARD)));
        seen.forget();
        assert_eq!(copy.get(), None);
    }

    #[test]
    fn every_piece_can_be_built_before_there_is_a_window() {
        let seen = Seen::new();
        let route = Route::new(of(CARD), of(CHIP), of(STAGE));
        let _ = watch(&seen, div()).into_any_element();
        let _ = fly("up", route, theme::MOTION_MOVE, theme::ease_move(), div(), div());
        let _ = grow("panel", route.back(), div(), div());
        let _ = rest("panel", route.back(), div(), div());
        let _ = shrink("panel-back", route, div(), div());
        assert_eq!(
            seen.get(),
            None,
            "a place is written when the element is drawn, not before"
        );
    }
}
