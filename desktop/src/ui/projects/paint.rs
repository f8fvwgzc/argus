//! What the two drawn pages share, the diagram of tables and the flame graph: a name that is cut to its
//! room, and the card that follows the mouse with the whole of it.

use gpui::{
    AnyElement, App, Bounds, FontWeight, Hsla, IntoElement, ParentElement as _, Pixels, Point, SharedString,
    Styled as _, TextAlign, TextRun, Window, anchored, deferred, div, font, point, px,
};
use gpui_component::v_flex;

use crate::theme::{self, Palette};

/// How a painted text looks.
#[derive(Debug, Clone, Copy)]
pub struct Ink {
    pub size: Pixels,
    pub color: Hsla,
    pub weight: FontWeight,
}

/// Paints `text` in the middle of the height of `room`, cut at its end when it is longer than the room. The
/// widths are measured, and gpui keeps what it measured for the next frame. Returns the width it took.
pub fn text_in(text: &SharedString, room: Bounds<Pixels>, ink: Ink, window: &mut Window, cx: &mut App) -> Pixels {
    if text.is_empty() || room.size.width <= Pixels::ZERO {
        return Pixels::ZERO;
    }
    let shape = |text: SharedString, window: &mut Window| {
        let run = TextRun {
            len: text.len(),
            font: gpui::Font {
                weight: ink.weight,
                ..font(theme::FONT)
            },
            color: ink.color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        window.text_system().shape_line(text, ink.size, &[run], None)
    };
    let mut line = shape(text.clone(), window);
    if line.width > room.size.width {
        // The sign for "cut" takes about this much of a line.
        let left = room.size.width - ink.size * 0.8;
        let fits = line.index_for_x(left.max(Pixels::ZERO)).unwrap_or(0);
        if fits == 0 {
            return Pixels::ZERO;
        }
        line = shape(format!("{}…", &text[..fits]).into(), window);
    }
    let height = ink.size * 1.4;
    let origin = point(room.origin.x, room.origin.y + (room.size.height - height) / 2.);
    line.paint(origin, height, TextAlign::Left, None, window, cx).ok();
    line.width
}

/// What the mouse points at, in words: the first line is its name, in full. It stands beside the mouse and
/// stays inside the window.
pub fn pointer_card(at: Point<Pixels>, lines: Vec<SharedString>, p: &Palette) -> AnyElement {
    let dim = p.dim;
    let card = v_flex()
        .max_w(px(480.))
        .px(theme::MD)
        .py(theme::SM)
        .gap(px(2.))
        .rounded(theme::RADIUS_ROW)
        .border_1()
        .border_color(p.line_strong)
        .bg(p.surface)
        .shadow_md()
        .text_size(theme::CAPTION)
        .text_color(p.ink)
        .children(lines.into_iter().enumerate().map(|(ix, line)| {
            let line = div().child(line);
            if ix == 0 {
                line.font_weight(FontWeight::MEDIUM)
            } else {
                line.text_color(dim)
            }
        }));
    deferred(
        anchored()
            .position(at + point(px(14.), px(18.)))
            .snap_to_window_with_margin(theme::SM)
            .child(card),
    )
    .into_any_element()
}
