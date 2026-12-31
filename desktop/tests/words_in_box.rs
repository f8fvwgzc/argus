//! The box around what a person wrote has room for its words, measured with the fonts of this Mac.
//!
//! The tests of the library have a text system that draws nothing: every letter is as wide as the
//! next. That a line is broken a second time in the box that was made for it shows only with real
//! widths. The real text system wants the main thread, so this is a program of its own and no
//! `#[test]`.

use std::sync::Arc;

use argus_desktop::theme;
use argus_desktop::ui::chat::{BUBBLE_LINE, BUBBLE_PAD, BUBBLE_WIDTH, bubble_width};
use gpui::{Pixels, SharedString, TextRun, TextSystem, WindowTextSystem};

/// How many lines a text of one line becomes in a box of this width.
fn lines_in(shaper: &WindowTextSystem, line: &str, size: Pixels, box_width: Pixels) -> usize {
    let run = TextRun {
        len: line.len(),
        font: gpui::font(theme::FONT),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let room = box_width - (BUBBLE_PAD + BUBBLE_LINE) * 2.;
    let text: SharedString = line.to_string().into();
    let shaped = shaper.shape_text(text, size, &[run], Some(room), None);
    let shaped = shaped.expect("the text is shaped");
    shaped.iter().map(|line| line.wrap_boundaries().len() + 1).sum()
}

fn main() {
    let real = gpui_platform::current_platform(true).text_system();
    let shaper = WindowTextSystem::new(Arc::new(TextSystem::new(real)));
    let size = theme::MESSAGE_USER;
    let lines = [
        "i",
        "Please fix #fix-login",
        "@saraa-agent look at src/auth/session.ts:42",
        "Сайн байна уу, #fix-login бэлэн үү?",
        "田中さん，これを見て。",
        "Wait… AVATAR WAVE To. (fi) 1/2",
    ];
    for line in lines {
        let wide = bubble_width(line, size, &shaper);
        assert!(wide < BUBBLE_WIDTH, "{line}: the box is as small as its text");
        assert_eq!(
            lines_in(&shaper, line, size, wide),
            1,
            "{line}: broken again in {wide:?}"
        );
        // The longest line decides, wherever it stands.
        let more = bubble_width(&format!("i\n{line}\ni"), size, &shaper);
        assert_eq!(more, wide, "{line}");
    }
    // Every length up to a full box and over it: one line in a box that is made for it, and the
    // whole width once a line has to be broken.
    let words = "Look at `api src/auth.ts:42` and #fix-login, then tell @tomo-agent what is wrong with it. ".repeat(3);
    let (mut small, mut full) = (0, 0);
    for end in 1..words.len() {
        let line = words[..end].trim_end();
        match bubble_width(line, size, &shaper) {
            wide if wide < BUBBLE_WIDTH => {
                assert_eq!(
                    lines_in(&shaper, line, size, wide),
                    1,
                    "{line}: broken again in {wide:?}"
                );
                small += 1;
            }
            wide => {
                assert_eq!(wide, BUBBLE_WIDTH);
                full += 1;
            }
        }
    }
    assert!(small > 50 && full > 50, "{small} fit, {full} do not");
    // One that nobody has to shape to know.
    assert_eq!(bubble_width(&"x".repeat(5_000), size, &shaper), BUBBLE_WIDTH);
    println!("words_in_box: ok, {} texts fit in one line", small + lines.len());
}
