//! Marks over a text that was rewritten: which words go, which come, and which stay.
//!
//! [`diff`] compares two texts word by word and gives the parts in reading order, each
//! [`Kind::Same`], [`Kind::Gone`] or [`Kind::New`]. Words, the spaces between them and the ends of
//! lines are all kept: the parts that are `Same` or `New` put together are exactly the text
//! after, those that are `Same` or `Gone` exactly the text before. [`text`] draws the parts as one
//! text that wraps: what goes in the palette's bad colour with a line through it, what comes in
//! the success colour with a line under it, each on a soft ground of its colour.
//!
//! **A text without spaces.** Chinese and Japanese are written without spaces between the words,
//! so a whole sentence would be one "word" that goes and comes when one character changed. There
//! every character is a piece of its own ([`stands_alone`]); a word of Latin letters or a number
//! inside such a text stays whole.
//!
//! The work is bounded: two texts with very many pieces are compared line by line, and two with
//! very many lines are shown as one part that goes and one that comes.
//!
//! The texts are the user's and the model's: nothing here logs them.

use gpui::{HighlightStyle, Hsla, StrikethroughStyle, StyledText, UnderlineStyle, px};

use crate::theme::Palette;

/// What a part of the compared texts is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// In both texts.
    Same,
    /// Only in the text before: it goes.
    Gone,
    /// Only in the text after: it comes.
    New,
}

/// A part of the compared texts, in reading order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub kind: Kind,
    pub text: String,
}

/// The most pairs of pieces (words of the one text times words of the other) that are compared
/// one by one. Two task details of 4,000 characters in words stay under it; more is compared by
/// lines. What both texts begin and end with is not counted, so a long text without spaces (each
/// character a piece) with a change in it stays under it too; two such texts of the greatest
/// length that neither begin nor end alike do not.
const WORK: usize = 4_000_000;

/// The parts of `before` and `after`, word by word. See the module's words for what holds.
pub fn diff(before: &str, after: &str) -> Vec<Span> {
    diff_within(before, after, WORK)
}

/// [`diff`] with the bound on its work given: the most pairs of pieces compared one by one.
fn diff_within(before: &str, after: &str, work: usize) -> Vec<Span> {
    if before == after {
        return spans_of(vec![(Kind::Same, before)]);
    }
    let (old, new) = (words(before), words(after));
    if let Some(parts) = compare(&old, &new, work) {
        return spans_of(soften(parts));
    }
    let (old, new) = (lines(before), lines(after));
    if let Some(parts) = compare(&old, &new, work) {
        return spans_of(parts);
    }
    spans_of(vec![(Kind::Gone, before), (Kind::New, after)])
}

/// Whether anything goes or comes.
pub fn changed(spans: &[Span]) -> bool {
    spans.iter().any(|span| span.kind != Kind::Same)
}

/// A mark at the end of a word: a piece of its own, so that "role." and "role," share their word.
fn is_mark(c: char) -> bool {
    matches!(c, ',' | '.' | ';' | ':' | '!' | '?' | ')')
}

/// Puts a piece to the others, a word that ends in marks as the word and its marks.
fn put<'a>(pieces: &mut Vec<&'a str>, piece: &'a str) {
    let word = piece.trim_end_matches(is_mark);
    if word.is_empty() || word.len() == piece.len() {
        pieces.push(piece);
    } else {
        pieces.push(word);
        pieces.push(&piece[word.len()..]);
    }
}

/// A character of a script that is written without spaces between its words: Han, Hiragana and
/// Katakana, and the marks and signs of full width that are used with them. Each is a piece of
/// its own. Letters and digits of full width are not: they make words, as Latin ones do. Hangul
/// is not either: Korean puts spaces between its words.
fn stands_alone(c: char) -> bool {
    let wide = matches!(
        u32::from(c),
        0x2E80..=0x2FDF     // radicals
            | 0x3001..=0x303F   // marks and signs: 、 。 「 」
            | 0x3041..=0x30FF   // Hiragana and Katakana
            | 0x31F0..=0x31FF   // more Katakana
            | 0x3400..=0x4DBF   // Han
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFF01..=0xFF9F   // forms of full and half width: ， ！ ？ （ ）
            | 0xFFE0..=0xFFEE
            | 0x20000..=0x323AF // rare Han
    );
    let letter = matches!(u32::from(c), 0xFF10..=0xFF19 | 0xFF21..=0xFF3A | 0xFF41..=0xFF5A);
    wide && !letter
}

/// A character that belongs to the one before it and never begins a piece: the two sound marks
/// of Japanese that are put onto a letter, and the signs that choose the form of a character.
fn joins(c: char) -> bool {
    matches!(
        u32::from(c),
        0x3099 | 0x309A | 0xFF9E | 0xFF9F | 0x200D | 0xFE00..=0xFE0F | 0xE0100..=0xE01EF
    )
}

/// The pieces of a text for a comparison by words: each word, the marks at its end, each run of
/// spaces between two words, each end of a line, and each character of a script without spaces
/// ([`stands_alone`]), in order. Put together they are the text.
fn words(text: &str) -> Vec<&str> {
    #[derive(PartialEq, Clone, Copy)]
    enum Piece {
        Word,
        Space,
        Line,
        /// One character that stands alone.
        Alone,
    }
    let kind = |c: char| match c {
        '\n' => Piece::Line,
        c if c.is_whitespace() => Piece::Space,
        c if stands_alone(c) => Piece::Alone,
        _ => Piece::Word,
    };
    let mut pieces = Vec::new();
    let mut start = 0;
    let mut last: Option<Piece> = None;
    for (at, c) in text.char_indices() {
        // What joins the character before it is of its piece, whatever that is.
        let (now, joined) = match last {
            Some(last) if joins(c) => (last, true),
            _ => (kind(c), false),
        };
        // An end of a line is a piece of its own, also after another one; so is a character
        // that stands alone.
        let own = !joined && matches!(now, Piece::Line | Piece::Alone);
        if last.is_some_and(|last| last != now || own) {
            put(&mut pieces, &text[start..at]);
            start = at;
        }
        last = Some(now);
    }
    if start < text.len() {
        put(&mut pieces, &text[start..]);
    }
    pieces
}

/// The lines of a text, each with its end. Put together they are the text.
fn lines(text: &str) -> Vec<&str> {
    text.split_inclusive('\n').collect()
}

/// The pieces of both lists in reading order, each marked: the longest row of pieces that both
/// have in the same order stays, the rest goes or comes. `None` when that would compare more
/// than `work` pairs.
fn compare<'a>(old: &[&'a str], new: &[&'a str], work: usize) -> Option<Vec<(Kind, &'a str)>> {
    // What both begin and end with needs no comparison.
    let head = old.iter().zip(new).take_while(|(a, b)| a == b).count();
    let (old_rest, new_rest) = (&old[head..], &new[head..]);
    let tail = old_rest
        .iter()
        .rev()
        .zip(new_rest.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let (a, b) = (&old_rest[..old_rest.len() - tail], &new_rest[..new_rest.len() - tail]);
    let (n, m) = (a.len(), b.len());
    if n.checked_mul(m).is_none_or(|pairs| pairs > work) || n.min(m) >= usize::from(u16::MAX) {
        return None;
    }
    // long[i][j]: how many pieces the ends a[i..] and b[j..] have in common, in order.
    let width = m + 1;
    let mut long = vec![0_u16; (n + 1) * width];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            long[i * width + j] = if a[i] == b[j] {
                long[(i + 1) * width + j + 1] + 1
            } else {
                long[(i + 1) * width + j].max(long[i * width + j + 1])
            };
        }
    }
    let mut parts: Vec<(Kind, &str)> = old[..head].iter().map(|piece| (Kind::Same, *piece)).collect();
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if a[i] == b[j] {
            parts.push((Kind::Same, a[i]));
            (i, j) = (i + 1, j + 1);
        } else if long[(i + 1) * width + j] >= long[i * width + j + 1] {
            parts.push((Kind::Gone, a[i]));
            i += 1;
        } else {
            parts.push((Kind::New, b[j]));
            j += 1;
        }
    }
    parts.extend(a[i..].iter().map(|piece| (Kind::Gone, *piece)));
    parts.extend(b[j..].iter().map(|piece| (Kind::New, *piece)));
    parts.extend(old[old.len() - tail..].iter().map(|piece| (Kind::Same, *piece)));
    Some(parts)
}

/// A space that stays between two words that change is no anchor to read by: "~~old~~ new
/// ~~words~~ ones" is harder to read than "~~old words~~ new ones". Such a space goes with the
/// words before it and comes with the words after it.
fn soften(parts: Vec<(Kind, &str)>) -> Vec<(Kind, &str)> {
    let changes = |part: Option<&(Kind, &str)>| part.is_some_and(|(kind, _)| *kind != Kind::Same);
    let mut out = Vec::with_capacity(parts.len() + 8);
    for (at, part) in parts.iter().enumerate() {
        let (kind, piece) = *part;
        let space = kind == Kind::Same && !piece.contains('\n') && piece.chars().all(char::is_whitespace);
        let before = at.checked_sub(1).and_then(|at| parts.get(at));
        if space && changes(before) && changes(parts.get(at + 1)) {
            out.push((Kind::Gone, piece));
            out.push((Kind::New, piece));
        } else {
            out.push((kind, piece));
        }
    }
    out
}

/// The marked pieces as parts: between two parts that stay, all that goes comes first and then
/// all that comes, and neighbours of one kind are one part. Empty parts are left out.
fn spans_of(parts: Vec<(Kind, &str)>) -> Vec<Span> {
    let mut spans: Vec<Span> = Vec::new();
    let (mut gone, mut new) = (String::new(), String::new());
    let put = |spans: &mut Vec<Span>, kind: Kind, text: &str| {
        if text.is_empty() {
            return;
        }
        match spans.last_mut().filter(|last| last.kind == kind) {
            Some(last) => last.text.push_str(text),
            None => spans.push(Span {
                kind,
                text: text.to_string(),
            }),
        }
    };
    for (kind, piece) in parts {
        match kind {
            Kind::Gone => gone.push_str(piece),
            Kind::New => new.push_str(piece),
            Kind::Same => {
                put(&mut spans, Kind::Gone, &std::mem::take(&mut gone));
                put(&mut spans, Kind::New, &std::mem::take(&mut new));
                put(&mut spans, Kind::Same, piece);
            }
        }
    }
    put(&mut spans, Kind::Gone, &gone);
    put(&mut spans, Kind::New, &new);
    spans
}

/// The parts of a kind put together: `Gone` leaves the text after, `New` the text before.
#[cfg(test)]
pub fn without(spans: &[Span], kind: Kind) -> String {
    let kept = spans.iter().filter(|span| span.kind != kind);
    kept.map(|span| span.text.as_str()).collect()
}

/// How strong the ground under a marked word is.
const GROUND: f32 = 0.14;

/// How a part of a kind is drawn; `None` for what stays.
fn style(kind: Kind, p: &Palette) -> Option<HighlightStyle> {
    let soft = |color: Hsla| Hsla { a: GROUND, ..color };
    match kind {
        Kind::Same => None,
        Kind::Gone => Some(HighlightStyle {
            color: Some(p.bad),
            background_color: Some(soft(p.bad)),
            strikethrough: Some(StrikethroughStyle {
                thickness: px(1.),
                color: Some(p.bad),
            }),
            ..Default::default()
        }),
        Kind::New => Some(HighlightStyle {
            color: Some(p.success),
            background_color: Some(soft(p.success)),
            underline: Some(UnderlineStyle {
                thickness: px(1.),
                color: Some(p.success),
                wavy: false,
            }),
            ..Default::default()
        }),
    }
}

/// The parts as one text that wraps, with its marks. Size, family and the colour of what stays
/// come from the element it is put into.
pub fn text(spans: &[Span], p: &Palette) -> StyledText {
    let mut whole = String::new();
    let mut marks = Vec::new();
    for span in spans {
        let start = whole.len();
        whole.push_str(&span.text);
        if let Some(style) = style(span.kind, p) {
            marks.push((start..whole.len(), style));
        }
    }
    StyledText::new(whole).with_highlights(marks)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn marked(spans: &[Span]) -> String {
        let part = |span: &Span| match span.kind {
            Kind::Same => span.text.clone(),
            Kind::Gone => format!("[-{}-]", span.text),
            Kind::New => format!("[+{}+]", span.text),
        };
        spans.iter().map(part).collect()
    }

    /// What must hold of every comparison.
    fn holds(before: &str, after: &str, spans: &[Span]) {
        assert_eq!(
            without(spans, Kind::New),
            before,
            "what stays and what goes is the text before"
        );
        assert_eq!(
            without(spans, Kind::Gone),
            after,
            "what stays and what comes is the text after"
        );
        assert!(spans.iter().all(|span| !span.text.is_empty()), "no empty part");
        let twice = spans.windows(2).any(|pair| pair[0].kind == pair[1].kind);
        assert!(!twice, "neighbours of one kind are one part: {}", marked(spans));
        // Between two parts that stay, what goes stands before what comes.
        let turned = spans
            .windows(2)
            .any(|pair| pair[0].kind == Kind::New && pair[1].kind == Kind::Gone);
        assert!(!turned, "{}", marked(spans));
        assert_eq!(changed(spans), before != after);
    }

    #[test]
    fn a_word_that_changes_goes_and_comes_and_the_rest_stays() {
        let shown = |before: &str, after: &str| {
            let spans = diff(before, after);
            holds(before, after, &spans);
            marked(&spans)
        };
        assert_eq!(
            shown("Say who presses what", "Say who signs what"),
            "Say who [-presses-][+signs+] what"
        );
        assert_eq!(
            shown("Link it", "Link it from the README"),
            "Link it[+ from the README+]"
        );
        assert_eq!(
            shown("Link it from the README", "Link it"),
            "Link it[- from the README-]"
        );
        assert_eq!(shown("docs/release.md", "docs/release.md"), "docs/release.md");
        assert_eq!(shown("", "README.md"), "[+README.md+]");
        assert_eq!(shown("README.md", ""), "[-README.md-]");
        assert_eq!(shown("", ""), "");
        // Words that follow each other change as one: the space between them is no anchor.
        assert_eq!(
            shown(
                "Name the checks before a release",
                "Name the tests and the sign-off before a release"
            ),
            "Name the [-checks-][+tests and the sign-off+] before a release"
        );
        assert_eq!(
            shown("old words here", "new ones here"),
            "[-old words-][+new ones+] here"
        );
        // A list of files, one on a line: a path is a word.
        assert_eq!(
            shown("docs/release.md", "docs/release.md\ndocs/rollback.md"),
            "docs/release.md[+\ndocs/rollback.md+]"
        );
        assert_eq!(
            shown("a.rs\nb.rs\nc.rs", "a.rs\nc.rs\nd.rs"),
            "a.rs\n[-b.rs\n-]c.rs[+\nd.rs+]"
        );
    }

    #[test]
    fn the_marks_at_the_end_of_a_word_are_pieces_of_their_own() {
        assert_eq!(
            words("Check: a role (or two)."),
            ["Check", ":", " ", "a", " ", "role", " ", "(or", " ", "two", ")."]
        );
        // A path, a number and marks alone stay whole.
        assert_eq!(
            words("docs/release.md 1.5 ..."),
            ["docs/release.md", " ", "1.5", " ", "..."]
        );
        let spans = diff("left without a role.", "left without a role and a stand-in.");
        let part = |kind, text: &str| Span {
            kind,
            text: text.into(),
        };
        assert_eq!(
            spans,
            [
                part(Kind::Same, "left without a role"),
                part(Kind::New, " and a stand-in"),
                part(Kind::Same, "."),
            ]
        );
        // Another mark after the same word: the word stays.
        let spans = diff("done in.", "done in, and more.");
        assert_eq!(spans[0], part(Kind::Same, "done in"));
        assert_eq!(without(&spans, Kind::Gone), "done in, and more.");
        assert_eq!(without(&spans, Kind::New), "done in.");
    }

    #[test]
    fn the_ends_of_lines_and_the_spaces_are_kept() {
        for (before, after) in [
            ("one\ntwo\n", "one\n\ntwo"),
            ("  lead and  two spaces ", "lead and two spaces"),
            ("a\tb", "a b"),
            ("\n\n", "\n"),
            ("x", " x "),
            ("Wörter über Ümläute", "Wörter ohne Ümläute"),
            ("步骤 一 二", "步骤 一 三"),
        ] {
            holds(before, after, &diff(before, after));
            holds(after, before, &diff(after, before));
        }
        assert_eq!(words("a  b\n\nc "), ["a", "  ", "b", "\n", "\n", "c", " "]);
        assert_eq!(words(""), [] as [&str; 0]);
        assert_eq!(lines("a\nb\n\nc"), ["a\n", "b\n", "\n", "c"]);
    }

    /// Numbers that look random and are the same on every run.
    struct Dice(u64);

    impl Dice {
        fn roll(&mut self, sides: usize) -> usize {
            self.0 = self
                .0
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            ((self.0 >> 33) as usize) % sides
        }

        fn text(&mut self, pieces: usize) -> String {
            const PIECES: [&str; 14] = [
                "the",
                "release",
                "check",
                "docs/release.md",
                "step",
                "who",
                " ",
                " ",
                " ",
                "  ",
                "\n",
                "\n\n",
                "é",
                "，",
            ];
            (0..pieces).map(|_| PIECES[self.roll(PIECES.len())]).collect()
        }

        /// `text` with some pieces taken out, put in or changed.
        fn edited(&mut self, text: &str) -> String {
            let mut pieces: Vec<String> = words(text).into_iter().map(str::to_string).collect();
            for _ in 0..self.roll(6) {
                let at = self.roll(pieces.len() + 1);
                match self.roll(3) {
                    0 if at < pieces.len() => _ = pieces.remove(at),
                    1 if at < pieces.len() => pieces[at] = self.text(1),
                    _ => pieces.insert(at.min(pieces.len()), self.text(2)),
                }
            }
            pieces.concat()
        }
    }

    #[test]
    fn what_stays_with_what_comes_is_the_text_after_on_many_pairs() {
        let mut dice = Dice(7);
        for round in 0..600 {
            let before = dice.text(round % 40);
            // Half of the pairs are a text and its edit, half are two texts of their own.
            let after = match round % 2 {
                0 => dice.edited(&before),
                _ => dice.text(round % 23),
            };
            holds(&before, &after, &diff(&before, &after));
            // With hardly any work allowed it falls back, and the same still holds.
            for work in [0, 4, 40] {
                holds(&before, &after, &diff_within(&before, &after, work));
            }
        }
    }

    #[test]
    fn long_texts_are_compared_by_lines_and_very_long_ones_not_at_all() {
        let before = "one two three\nfour five six\nseven eight nine\n";
        let after = "one two three\nfour 5 six\nseven eight nine\n";
        // Enough for the words: one word changes.
        assert_eq!(
            marked(&diff_within(before, after, 100)),
            "one two three\nfour [-five-][+5+] six\nseven eight nine\n"
        );
        // What both begin and end with is never compared: one pair is all there is to do.
        assert_eq!(marked(&diff_within(before, after, 1)), marked(&diff(before, after)));
        // Not enough for the words in the middle, enough for the lines: whole lines.
        let (before, after) = ("a b c\nd e f\ng h i\nj k l\n", "a b c\nd E F\ng H i\nj k l\n");
        let by_lines = diff_within(before, after, 4);
        assert_eq!(marked(&by_lines), "a b c\n[-d e f\ng h i\n-][+d E F\ng H i\n+]j k l\n");
        holds(before, after, &by_lines);
        // Not even that: one part goes, one comes.
        let (before, after) = ("a\nb\nc\nd\n", "e\nf\ng\nh\n");
        let whole = diff_within(before, after, 3);
        assert_eq!(marked(&whole), "[-a\nb\nc\nd\n-][+e\nf\ng\nh\n+]");
        holds(before, after, &whole);

        // Two details of the greatest length a task has are still compared word by word, and
        // texts far beyond it end too.
        let mut dice = Dice(11);
        let detail: String = (0..800).map(|n| format!("word{} ", n % 37)).collect();
        assert!(detail.len() > 4_000);
        let edited = dice.edited(&detail);
        let spans = diff(&detail, &edited);
        holds(&detail, &edited, &spans);
        let (long, other) = (dice.text(30_000), dice.text(30_000));
        holds(&long, &other, &diff(&long, &other));
    }

    #[test]
    fn a_text_without_spaces_is_compared_character_by_character() {
        let shown = |before: &str, after: &str| {
            let spans = diff(before, after);
            holds(before, after, &spans);
            holds(after, before, &diff(after, before));
            marked(&spans)
        };
        // One sentence without a space is not one word: only what changed is marked.
        assert_eq!(
            shown("修正する。テストを書く。", "修正する。テストを追加する。"),
            "修正する。テストを[-書く-][+追加する+]。"
        );
        assert_eq!(shown("步骤一二", "步骤一三"), "步骤一[-二-][+三+]");
        assert_eq!(
            shown("カタカナとひらがな", "カタカナとかな"),
            "カタカナと[-ひらが-][+か+]な"
        );
        // Words of Latin letters and numbers inside such a text stay whole, with the marks at
        // their end as before; letters and digits of full width are words too.
        assert_eq!(
            words("API呼び出しを3個、test.rsに書く。"),
            [
                "API", "呼", "び", "出", "し", "を", "3", "個", "、", "test.rs", "に", "書", "く", "。"
            ]
        );
        assert_eq!(shown("APIを呼ぶ", "SDKを呼ぶ"), "[-API-][+SDK+]を呼ぶ");
        assert_eq!(shown("全１２件", "全１３件"), "全[-１２-][+１３+]件");
        assert_eq!(words("ＡＢＣ（ｘ）"), ["ＡＢＣ", "（", "ｘ", "）"]);
        // A mark of full width after a Latin word is a piece of its own, like "." and ",".
        assert_eq!(shown("done，next", "done。next"), "done[-，-][+。+]next");
        // A sound mark that is put onto a letter stays with its letter.
        assert_eq!(words("か\u{3099}き"), ["か\u{3099}", "き"]);
        assert_eq!(words("ｶ\u{FF9E}ｷ"), ["ｶ\u{FF9E}", "ｷ"]);
        // Korean has spaces between its words: a word stays whole.
        assert_eq!(words("작업 목록"), ["작업", " ", "목록"]);
        assert!(stands_alone('修') && stands_alone('あ') && stands_alone('。'));
        assert!(!stands_alone('a') && !stands_alone('é') && !stands_alone('１') && !stands_alone('\u{3000}'));

        // What must hold of every comparison holds of such texts too, with and without the
        // work it takes allowed.
        const LETTERS: [&str; 12] = ["修", "正", "す", "る", "。", "テ", "ス", "ト", "を", "API", " ", "\n"];
        let mut dice = Dice(23);
        let text = |dice: &mut Dice, pieces: usize| -> String {
            (0..pieces).map(|_| LETTERS[dice.roll(LETTERS.len())]).collect()
        };
        for round in 0..300 {
            let before = text(&mut dice, round % 40);
            let after = match round % 2 {
                0 => dice.edited(&before),
                _ => text(&mut dice, round % 23),
            };
            holds(&before, &after, &diff(&before, &after));
            for work in [0, 4, 40] {
                holds(&before, &after, &diff_within(&before, &after, work));
            }
        }
    }

    #[test]
    fn the_work_stays_bounded_for_a_long_text_without_spaces() {
        // A detail of the greatest length a task has, without one space, and one character of
        // it changed: what both begin and end with is not compared, so the one character is marked.
        let detail: String = "修正する。テストを書く。".chars().cycle().take(4_000).collect();
        let mut changed: Vec<char> = detail.chars().collect();
        changed[2_000] = '直';
        let changed: String = changed.into_iter().collect();
        let spans = diff(&detail, &changed);
        holds(&detail, &changed, &spans);
        let marks: Vec<&Span> = spans.iter().filter(|span| span.kind != Kind::Same).collect();
        assert_eq!(marks.len(), 2);
        assert_eq!((marks[0].text.chars().count(), marks[1].text.as_str()), (1, "直"));
        // Two such details that neither begin nor end alike are more pairs than are compared
        // one by one (4,000 times 4,000): they are not compared by characters, and the parts
        // still add up.
        let other: String = "確認して、手順を直す！".chars().cycle().take(4_000).collect();
        assert!(words(&detail).len() * words(&other).len() > WORK);
        let whole = diff(&detail, &other);
        holds(&detail, &other, &whole);
        assert_eq!(marked(&whole), format!("[-{detail}-][+{other}+]"));
    }

    #[test]
    fn what_goes_is_struck_in_the_bad_colour_and_what_comes_is_underlined_in_the_success_colour() {
        for p in [Palette::light(), Palette::dark()] {
            assert_eq!(style(Kind::Same, &p), None);
            let gone = style(Kind::Gone, &p).unwrap();
            assert_eq!(gone.color, Some(p.bad));
            assert_eq!(gone.strikethrough.map(|line| line.color), Some(Some(p.bad)));
            assert!(gone.underline.is_none());
            let new = style(Kind::New, &p).unwrap();
            assert_eq!(new.color, Some(p.success));
            assert_eq!(
                new.underline.map(|line| (line.color, line.wavy)),
                Some((Some(p.success), false))
            );
            assert!(new.strikethrough.is_none());
            // The ground is the same colour, soft.
            for (style, color) in [(gone, p.bad), (new, p.success)] {
                let ground = style.background_color.unwrap();
                assert_eq!((ground.h, ground.s, ground.l), (color.h, color.s, color.l));
                assert!(ground.a > 0.05 && ground.a < 0.25);
            }
        }
    }
}
