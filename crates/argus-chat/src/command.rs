//! How a command is shown in a chat: as the model wrote it, with nothing in it that
//! nobody sees.

pub(crate) use argus_core::command_line::{joined, shell_words, Own};

/// `text` with the characters written out that nobody sees, or that turn round
/// what stands beside them.
pub(crate) fn visible(text: &str) -> String {
    let mut shown = String::with_capacity(text.len());
    let mut emoji = false;
    for c in text.chars() {
        // They make another emoji of the one before them.
        let joins = matches!(c, '\u{200d}' | '\u{fe00}'..='\u{fe0f}');
        let hidden = if joins { !emoji } else { is_hidden(c) };
        match hidden {
            true => shown.extend(c.escape_unicode()),
            false => shown.push(c),
        }
        emoji = !hidden && (joins || matches!(c, '\u{2190}'..='\u{2bff}' | '\u{1f000}'..='\u{1faff}'));
    }
    shown
}

/// The same for a command or a path. A blank that is no space is a part of a
/// name there: `./build\u{a0}clean` is another file than `./build`.
pub(crate) fn exact(name: &str) -> String {
    let mut shown = visible(name);
    let blank = |c: &char| c.is_whitespace() && !matches!(c, ' ' | '\n' | '\t');
    while let Some(c) = shown.chars().find(blank) {
        shown = shown.replace(c, &c.escape_unicode().to_string());
    }
    shown
}

/// So many empty lines, and so many blanks in a line, are shown as they are.
const EMPTY_LINES: usize = 3;
const BLANKS: usize = 100;

/// A command with words in place of a long gap: what stands behind one would be out of
/// sight, and a yes allows that too.
pub(crate) fn without_gaps(command: &str) -> String {
    let mut shown = String::with_capacity(command.len());
    let mut rest = command;
    while let Some(at) = rest.find([' ', '\t', '\n']) {
        let (before, gap) = rest.split_at(at);
        rest = gap.trim_start_matches([' ', '\t', '\n']);
        let gap = &gap[..gap.len() - rest.len()];
        shown.push_str(before);
        let empty = gap.matches('\n').count().saturating_sub(1);
        if empty > EMPTY_LINES {
            shown.push_str(&format!("\n[{empty} empty lines]\n"));
        } else if gap.len() > BLANKS {
            shown.push_str(&format!(" [{} blanks] ", gap.len()));
        } else {
            shown.push_str(gap);
        }
    }
    shown + rest
}

/// Control characters, what Unicode has as "default ignorable", and others that
/// leave no mark.
fn is_hidden(c: char) -> bool {
    match c {
        '\n' | '\t' => false,
        '\u{ad}' | '\u{34f}' | '\u{61c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}' => true,
        '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' => true,
        '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{feff}' | '\u{ffa0}' => true,
        '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}' | '\u{1d173}'..='\u{1d17a}' => true,
        '\u{e0000}'..='\u{e0fff}' => true,
        c => c.is_control(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_hides_behind_a_long_gap() {
        let gap = |lines: usize| format!("npm test{}rm -rf build", "\n".repeat(lines));
        assert_eq!(without_gaps(&gap(4)), gap(4), "three empty lines");
        assert_eq!(without_gaps(&gap(25)), "npm test\n[24 empty lines]\nrm -rf build");
        let blank = without_gaps(&gap(6).replace("\n\n", "\n  \t\n"));
        assert_eq!(
            blank, "npm test\n[5 empty lines]\nrm -rf build",
            "a line of blanks is empty"
        );
        let wide = |blanks: usize| format!("ls{}; rm -rf build", " ".repeat(blanks));
        assert_eq!(without_gaps(&wide(100)), wide(100));
        assert_eq!(without_gaps(&wide(400)), "ls [400 blanks] ; rm -rf build");
        for same in ["", "ls", "cat <<EOF\n  a\n\n\tb\nEOF\n"] {
            assert_eq!(without_gaps(same), same);
        }
    }

    #[test]
    fn nothing_in_a_command_is_invisible() {
        assert_eq!(visible("ls\n\tä 日本"), "ls\n\tä 日本");
        assert_eq!(
            visible("a\u{202e}b\u{200b}\r\u{1b}[8m"),
            r"a\u{202e}b\u{200b}\u{d}\u{1b}[8m"
        );
        for seen in ["\u{26a0}\u{fe0f} x", "\u{1f469}\u{200d}\u{1f4bb}", "10\u{202f}MB"] {
            assert_eq!(visible(seen), seen);
        }
        let hidden = "npm\u{200d}\u{200d}\u{fe0f}\u{3164}\u{2800}\u{e0100}";
        assert_eq!(visible(hidden), r"npm\u{200d}\u{200d}\u{fe0f}\u{3164}\u{2800}\u{e0100}");
        // The shell takes the first of them for one word.
        assert_eq!(
            exact("./build\u{a0}clean a\u{3000}b\u{a0}\n"),
            "./build\\u{a0}clean a\\u{3000}b\\u{a0}\n"
        );
    }
}
