//! The rule `repeat_lines`: lines a command prints that already stand, whole and in the
//! same order, in an earlier output of the request become one line that names the place.
//!
//! What goes out for a text follows from the text and from what stands before it in the
//! request ([`Above`]), and from nothing else. So an item keeps its bytes in every later
//! request, after a restart and in a copy of the conversation, and it has its lines
//! again where the earlier copy is gone. A later version works the same items out again:
//! what is made of a text may never change, or a running conversation loses the
//! provider's cache.

use argus_core::names;
use argus_retrieve::budget::count;
use std::borrow::Cow;
use std::cmp::Reverse;
use std::collections::hash_map::DefaultHasher;
use std::collections::{BinaryHeap, HashMap};
use std::hash::{Hash, Hasher};
use std::ops::Range;

/// Fewer lines or tokens in a row go out again: the line that stands for them costs some
/// sixty tokens, and the reader has to look the place up.
const MIN_LINES: usize = 20;
const MIN_TOKENS: usize = 400;

/// Lines looked up together. What stands above is remembered by the windows that start at
/// every tenth line: any [`MIN_LINES`] lines in a row have a whole one of those.
const WINDOW: usize = MIN_LINES / 2;
/// A window has at least so many different lines: blank ones and closing brackets stand
/// everywhere.
const DIFFERENT: usize = 3;
/// Places remembered of one window: the latest.
const PLACES: usize = 16;
/// Lines compared at most for each line of a text. One that says the same over and over
/// has a match at every place.
const COMPARED: usize = 64;
/// Characters shown of a command and of a line.
const COMMAND: usize = 80;
const LINE: usize = 60;

/// What commands printed and the request shows so far, in its order. For one request.
#[derive(Debug, Default)]
pub struct Above {
    /// Texts not looked into yet. A request in which every item was decided before
    /// asks for none of them.
    waiting: Vec<(String, Option<String>)>,
    shown: Vec<Shown>,
    /// The hash of a window -> where it starts: the text among those shown, and the line.
    windows: HashMap<u64, Vec<(usize, usize)>>,
    state: u64,
}

/// Lines that stand in the request without a gap, and the command that printed them.
#[derive(Debug)]
struct Shown {
    text: Text<'static>,
    command: Option<String>,
}

/// An output without the lines that stand above.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Shorter {
    pub text: String,
    /// The bytes of the output that are left out, whole lines each.
    pub left_out: Vec<Range<usize>>,
}

/// Lines of a text that stand above as well. The order is the one they are taken in: the
/// longest first, and of two as long the one that stands later above.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct Run {
    lines: usize,
    /// Where they stand, as in [`Above::windows`].
    above: (usize, usize),
    /// Their first line in the text.
    start: Reverse<usize>,
}

impl Run {
    fn range(&self) -> Range<usize> {
        self.start.0..self.start.0 + self.lines
    }

    fn part(&self, of: Range<usize>) -> Run {
        let (text, line) = self.above;
        Run {
            lines: of.len(),
            above: (text, line + of.start - self.start.0),
            start: Reverse(of.start),
        }
    }
}

/// Whether a text can have a run of lines that counts.
pub fn long_enough(text: &str) -> bool {
    text.len() >= MIN_TOKENS && text.lines().nth(MIN_LINES - 1).is_some()
}

/// The parts of `text` in front of, between and behind the bytes `left_out` of it.
fn without<'t>(text: &'t str, left_out: &[Range<usize>]) -> Vec<&'t str> {
    let mut from = 0;
    let mut parts = Vec::with_capacity(left_out.len() + 1);
    for gap in left_out {
        parts.push(&text[from..gap.start]);
        from = gap.end;
    }
    parts.push(&text[from..]);
    parts
}

impl Above {
    /// What stands here, as one number: another one where anything before it is different.
    pub fn state(&self) -> u64 {
        self.state
    }

    /// `text`, the output `id`, goes out next, without the bytes `left_out` of it. `command`
    /// is the one that printed it, when that is known.
    pub fn show(&mut self, id: &str, text: &str, left_out: &[Range<usize>], command: Option<&str>) {
        let mut state = DefaultHasher::new();
        (self.state, id, left_out).hash(&mut state);
        self.state = state.finish();
        for part in without(text, left_out).into_iter().filter(|part| long_enough(part)) {
            self.waiting.push((part.to_string(), command.map(str::to_string)));
        }
    }

    /// `text` without the lines that stand above. `None` when no run of them counts.
    pub fn shorten(&mut self, text: &str) -> Option<Shorter> {
        if !long_enough(text) {
            return None;
        }
        self.look_into_waiting();
        let text = Text::of(Cow::Borrowed(text));
        let (mut out, mut left_out, mut from) = (String::new(), Vec::new(), 0);
        for run in self.runs(&text) {
            let gap = text.starts[run.range().start]..text.starts[run.range().end];
            out.push_str(&text.all[from..gap.start]);
            out.push_str(&note(
                run.lines,
                text.lines(run.range()),
                self.shown[run.above.0].command.as_deref(),
            ));
            if text.all[..gap.end].ends_with('\n') {
                out.push('\n');
            }
            from = gap.end;
            left_out.push(gap);
        }
        out.push_str(&text.all[from..]);
        (!left_out.is_empty()).then_some(Shorter { text: out, left_out })
    }

    fn look_into_waiting(&mut self) {
        for (text, command) in std::mem::take(&mut self.waiting) {
            let text = Text::of(Cow::Owned(text));
            for line in (0..text.len()).step_by(WINDOW) {
                let Some(window) = text.window(line) else { continue };
                let places = self.windows.entry(window).or_default();
                if places.len() == PLACES {
                    places.remove(0);
                }
                places.push((self.shown.len(), line));
            }
            self.shown.push(Shown { text, command });
        }
    }

    /// The lines of `text` that go out as a place, in its order.
    fn runs(&self, text: &Text) -> Vec<Run> {
        let mut found = BinaryHeap::from(self.matches(text));
        let mut taken = vec![false; text.len()];
        let mut runs = Vec::new();
        while let Some(run) = found.pop() {
            let free: Vec<Range<usize>> = free(&taken, run.range()).collect();
            if free != [run.range()] {
                // The rest of it may be shorter than another run.
                let parts = free.into_iter().filter(|part| part.len() >= MIN_LINES);
                found.extend(parts.map(|part| run.part(part)));
                continue;
            }
            let lines = text.lines(run.range());
            if lines.len() >= MIN_TOKENS && count(lines) >= MIN_TOKENS {
                taken[run.range()].fill(true);
                runs.push(run);
            }
        }
        runs.sort_by_key(|run| run.start.0);
        runs
    }

    /// Every place where [`MIN_LINES`] lines of `text` or more stand above, each as long as
    /// the lines are the same.
    fn matches(&self, text: &Text) -> Vec<Run> {
        let mut left = COMPARED * text.len();
        // The line up to which a text above was compared, by how far the two are apart.
        let mut compared: HashMap<(usize, usize), usize> = HashMap::new();
        let mut found = Vec::new();
        for at in 0..text.len() {
            let places = text.window(at).and_then(|window| self.windows.get(&window));
            for &(of, line) in places.into_iter().flatten() {
                let apart = (of, line + text.len() - at);
                if compared.get(&apart).is_some_and(|end| at < *end) {
                    continue;
                }
                let above = &self.shown[of].text;
                let same = |a: usize, b: usize| text.lines(a..a + 1) == above.lines(b..b + 1);
                let ahead = (text.len() - at).min(above.len() - line);
                let before = (1..=at.min(line)).take_while(|n| same(at - n, line - n)).count();
                let after = (0..ahead).take_while(|n| same(at + n, line + n)).count();
                compared.insert(apart, at + after);
                if before + after >= MIN_LINES {
                    found.push(Run {
                        lines: before + after,
                        above: (of, line - before),
                        start: Reverse(at - before),
                    });
                }
                left = left.saturating_sub(before + after + 1);
                if left == 0 {
                    return found;
                }
            }
        }
        found
    }
}

/// The parts of `range` that are not taken.
fn free(taken: &[bool], range: Range<usize>) -> impl Iterator<Item = Range<usize>> + '_ {
    let mut from = range.start;
    std::iter::from_fn(move || {
        let start = (from..range.end).find(|at| !taken[*at])?;
        from = (start..range.end).find(|at| taken[*at]).unwrap_or(range.end);
        Some(start..from)
    })
}

/// The line that stands for `lines`, `n` of them. Nothing is wrong with the output, and it
/// says so: a model that takes a file for broken or short reads it again, or repairs it.
fn note(n: usize, lines: &str, command: Option<&str>) -> String {
    let place = match command {
        Some(command) => {
            let line = command.split_whitespace().collect::<Vec<_>>().join(" ");
            format!("the output of `{}`", cut(&line, COMMAND))
        }
        None => "an earlier output".to_string(),
    };
    let mut said = lines.lines().map(str::trim).filter(|line| !line.is_empty());
    let first = said.next().unwrap_or_default();
    let last = said.next_back().unwrap_or(first);
    format!(
        "{} {n} lines of this output are left out here, because they stand unchanged further up, in {place}: from \"{}\" to \"{}\".",
        names::note(),
        cut(first, LINE),
        cut(last, LINE)
    )
}

fn cut(text: &str, most: usize) -> String {
    match text.char_indices().nth(most) {
        Some((end, _)) => format!("{}...", &text[..end]),
        None => text.to_string(),
    }
}

/// A text and its lines. Two lines are the same when all their bytes are, the `\r` of a
/// Windows line end too.
#[derive(Debug)]
struct Text<'a> {
    all: Cow<'a, str>,
    /// Where each line starts, and at last where the text ends.
    starts: Vec<usize>,
}

impl<'a> Text<'a> {
    fn of(all: Cow<'a, str>) -> Text<'a> {
        let next = all.match_indices('\n').map(|(at, _)| at + 1);
        let mut starts: Vec<usize> = std::iter::once(0).chain(next).collect();
        if starts.last() != Some(&all.len()) {
            starts.push(all.len());
        }
        Text { all, starts }
    }

    fn len(&self) -> usize {
        self.starts.len() - 1
    }

    /// Lines of it, without the end of the last one: a text may stop without one.
    fn lines(&self, range: Range<usize>) -> &str {
        let lines = &self.all[self.starts[range.start]..self.starts[range.end]];
        lines.strip_suffix('\n').unwrap_or(lines)
    }

    /// The hash of the [`WINDOW`] lines from `line` on, when they are there and say something.
    fn window(&self, line: usize) -> Option<u64> {
        let range = line..line + WINDOW;
        if range.end > self.len() {
            return None;
        }
        let mut different: Vec<&str> = Vec::with_capacity(DIFFERENT);
        for line in range.clone().map(|line| self.lines(line..line + 1).trim()) {
            if !different.contains(&line) {
                different.push(line);
            }
            if different.len() == DIFFERENT {
                let mut hash = DefaultHasher::new();
                self.lines(range).hash(&mut hash);
                return Some(hash.finish());
            }
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Lines no two of which are the same, some twenty tokens each.
    fn numbered(what: &str, numbers: Range<usize>) -> String {
        numbers
            .map(|n| format!("    let {what}_{n} = weigh(&panel, {n} * 7); // shelf {}\n", n % 13))
            .collect()
    }

    /// `text` as it goes out behind these, each whole and printed by nobody knows what.
    fn behind(shown: &[&str], text: &str) -> Option<Shorter> {
        let mut above = Above::default();
        for (n, text) in shown.iter().enumerate() {
            above.show(&n.to_string(), text, &[], None);
        }
        above.shorten(text)
    }

    /// The lines of `shorter` that stand for others.
    fn notes(shorter: &Shorter) -> Vec<&str> {
        shorter
            .text
            .lines()
            .filter(|line| line.starts_with("argus: "))
            .collect()
    }

    #[test]
    fn a_file_read_again_after_a_change_shows_what_changed() {
        let file = numbered("weight", 0..200);
        let changed = file.replace("weigh(&panel, 90 * 7)", "weigh(&door, 90 * 7)");
        let mut above = Above::default();
        above.show("a", &file, &[], Some("cat src/pack.rs"));
        let shorter = above.shorten(&changed).unwrap();
        let line = |n: usize, first: usize, last: usize| {
            format!(
                "argus: {n} lines of this output are left out here, because they stand unchanged further up, in the output of `cat src/pack.rs`: from \"let weight_{first} = weigh(&panel, {first} * 7); // shelf {}\" to \"let weight_{last} = weigh(&panel, {last} * 7); // shelf {}\".\n",
                first % 13,
                last % 13
            )
        };
        assert_eq!(
            shorter.text,
            format!(
                "{}    let weight_90 = weigh(&door, 90 * 7); // shelf 12\n{}",
                line(90, 0, 89),
                line(109, 91, 199)
            )
        );
        let kept: String = shorter.left_out.iter().map(|gap| &changed[gap.clone()]).collect();
        assert_eq!(
            kept.len() + "    let weight_90 = weigh(&door, 90 * 7); // shelf 12\n".len(),
            changed.len()
        );
        assert_eq!(above.shorten(&numbered("height", 0..200)), None);
    }

    /// The numbers and the words of the line are as sent before, for every conversation that
    /// goes on after an update: never change them.
    #[test]
    fn what_is_made_of_a_text_is_the_same_in_every_version() {
        let hash = |shorter: Option<Shorter>| blake3::hash(shorter.unwrap().text.as_bytes()).to_hex()[..10].to_string();
        let (one, other) = (numbered("weight", 0..150), numbered("height", 0..90));
        let mixed = format!("{other}\nchanged\n{one}");
        let windows = one.replace('\n', "\r\n");
        let long = format!(
            "{other}{}\n{}",
            "x".repeat(100_000),
            numbered("weight_of_the_packed_panel", 0..90)
        );
        let command = "for part in $(ls parts);\n  do ./plant build --part \"$part\" --shelf 4 --with-labels --and-report 2>&1; done";
        let mut named = Above::default();
        named.show("a", &long, &[], Some(command));
        assert_eq!(
            [
                hash(behind(&[&one, &other], &mixed)),
                hash(behind(&[&windows], &windows[..windows.len() - 2])),
                hash(named.shorten(&format!("{long}and more"))),
                hash(behind(&[&json(400), &json(300)], &json(350))),
            ],
            ["066fef438d", "1c5c64abb6", "abbb986623", "82f14e0ecb"]
        );
    }

    /// An array whose objects are all alike: it matches itself at every fourth line.
    fn json(objects: usize) -> String {
        let object = "  {\n    \"part\": \"panel\",\n    \"weight\": 7\n  },\n";
        format!("[\n{}]\n", object.repeat(objects))
    }

    #[test]
    fn a_run_counts_from_twenty_lines_and_four_hundred_tokens_on() {
        let cut = |text: &str| behind(&[text], &format!("{text}more\n")).is_some();
        let long = |n: usize| numbered("weight_of_the_panel", 0..n);
        assert!(count(&long(19)) > MIN_TOKENS);
        assert_eq!([19, 20].map(|n| cut(&long(n))), [false, true]);
        // Twenty lines, the last of which has the tokens.
        let short: String = (0..19).map(|n| format!("part {n}\n")).collect();
        let text = |words: usize| format!("{short}last{}\n", " word".repeat(words));
        let enough = (0..MIN_TOKENS)
            .find(|n| count(text(*n).trim_end()) == MIN_TOKENS)
            .unwrap();
        assert_eq!([enough - 1, enough].map(|n| cut(&text(n))), [false, true]);
    }

    #[test]
    fn the_longest_run_goes_first_and_of_two_the_later_copy() {
        let file = numbered("weight", 0..300);
        let part = |lines: Range<usize>| numbered("weight", lines);
        let mut above = Above::default();
        above.show("a", &part(0..120), &[], Some("head -120 pack.rs"));
        above.show("b", &part(1..300), &[], Some("tail -n +2 pack.rs"));
        // One line stays, rather than two places.
        let shorter = above.shorten(&file).unwrap();
        assert_eq!(shorter.text.lines().count(), 2, "{}", shorter.text);
        assert!(shorter.text.starts_with("    let weight_0 = ") && notes(&shorter)[0].contains("`tail -n +2 pack.rs`"));
        // The same lines stand twice, at other numbers.
        above.show("c", &format!("a\nb\nc\n{}", part(1..300)), &[], Some("again"));
        assert!(notes(&above.shorten(&file).unwrap())[0].contains("`again`"));
        // What the longest run leaves is looked for by itself.
        let mut above = Above::default();
        above.show("a", &part(0..200), &[], Some("first"));
        above.show("b", &part(150..500), &[], Some("second"));
        let shorter = above.shorten(&part(0..500)).unwrap();
        let said = notes(&shorter);
        assert!(
            said[0].contains(" 150 lines ") && said[0].contains("`first`"),
            "{said:?}"
        );
        assert!(
            said[1].contains(" 350 lines ") && said[1].contains("`second`"),
            "{said:?}"
        );
        assert_eq!(shorter.text.lines().count(), 2);
    }

    #[test]
    fn only_lines_that_are_shown_are_a_place() {
        let file = numbered("weight", 0..200);
        let mut above = Above::default();
        above.show("a", &file, &[], Some("first"));
        let changed = file.replace("weight_90 ", "height_90 ");
        let shorter = above.shorten(&changed).unwrap();
        above.show("b", &changed, &shorter.left_out, Some("second"));
        // The lines that were left out stand in the first output only.
        assert!(notes(&above.shorten(&changed).unwrap())
            .iter()
            .all(|line| line.contains("`first`")));
        let mut without_the_first = Above::default();
        without_the_first.show("b", &changed, &shorter.left_out, Some("second"));
        assert_eq!(without_the_first.shorten(&changed), None);
        // Lines on both sides of a gap are no run.
        let mut above = Above::default();
        let line = |n: usize| changed.match_indices('\n').nth(n).unwrap().0 + 1;
        let gap = line(18)..line(50);
        above.show("b", &changed, std::slice::from_ref(&gap), None);
        let around = format!("{}{}", &changed[..line(18)], &changed[line(50)..line(68)]);
        assert_eq!(above.shorten(&around), None);
        let below = above.shorten(&changed).unwrap();
        assert!(below.text.starts_with("    let weight_0 = "), "{}", below.text);
        assert_eq!(without(&changed, &below.left_out), [&changed[..line(50)], ""]);
    }

    #[test]
    fn blank_lines_and_brackets_are_no_place_and_do_not_cost_much() {
        let braces = "}\n\n".repeat(50_000);
        assert_eq!(behind(&[&braces, &braces], &braces), None);
        // The lines behind them are found, and theirs go with them.
        let text = format!("{braces}{}", numbered("weight", 0..100));
        let shorter = behind(&[&text], &text).unwrap();
        assert_eq!(shorter.text.lines().count(), 1);
        // One that repeats itself matches everywhere, and is still found once.
        let shorter = behind(&[&json(20_000), &json(20_000)], &json(20_000)).unwrap();
        assert_eq!(shorter.text.lines().count(), 1, "{}", shorter.text);
    }

    #[test]
    fn lines_of_any_kind_stay_as_they_are() {
        let lines = numbered("weight", 0..60);
        let huge = "x".repeat(100_000);
        assert_eq!(behind(&[&huge, &huge], &huge), None);
        assert_eq!(behind(&[&lines], ""), None);
        for text in [
            lines.replace('\n', "\r\n"),
            lines.replace("    ", "\t"),
            lines.replace("shelf", "\u{2026}\u{1f980}"),
            format!("{lines}{huge}\n"),
        ] {
            let shorter = behind(&[&text], &format!("before\r\n\t{huge}\n{text}after\tit")).unwrap();
            assert!(shorter.text.starts_with(&format!("before\r\n\t{huge}\nargus: ")));
            assert!(shorter.text.ends_with(".\nafter\tit"));
            // Another line end makes another line.
            assert_eq!(behind(&[&text], &text.replace('\n', " \n")), None);
        }
        // A text that stops without a line end has none afterwards.
        let shorter = behind(&[&lines], lines.trim_end()).unwrap();
        assert!(shorter.text.ends_with("\"."), "{}", shorter.text);
        assert!(behind(&[lines.trim_end()], &lines).unwrap().text.ends_with("\".\n"));
    }

    #[test]
    fn the_state_says_what_stands_above() {
        let state = |shown: &[(&str, &[Range<usize>])]| {
            let mut above = Above::default();
            shown.iter().for_each(|(id, gaps)| above.show(id, "a\nb\n", gaps, None));
            above.state()
        };
        assert_eq!(state(&[("a", &[]), ("b", &[])]), state(&[("a", &[]), ("b", &[])]));
        let gap = 0..2;
        let others = [
            state(&[]),
            state(&[("a", &[])]),
            state(&[("b", &[]), ("a", &[])]),
            state(&[("a", &[]), ("b", std::slice::from_ref(&gap))]),
        ];
        assert!(others.iter().all(|other| *other != state(&[("a", &[]), ("b", &[])])));
    }

    /// Whatever the texts are: what is left out stands above, in one piece that is shown,
    /// and no run that counts is missed.
    #[test]
    fn of_any_texts_only_what_stands_above_is_left_out() {
        // Always the same numbers, so that a failure is one that comes again.
        let mut random = 7u64;
        let mut next = |below: usize| {
            random = random
                .wrapping_mul(6_364_136_223_846_793_005)
                .wrapping_add(1_442_695_040_888_963_407);
            (random >> 33) as usize % below
        };
        for _ in 0..20 {
            let pieces: Vec<String> = (0..6)
                .map(|n| numbered(["weight", "height", "width"][n % 3], n * 40..n * 40 + 15 + next(60)))
                .collect();
            let mut above = Above::default();
            let mut shown: Vec<String> = Vec::new();
            for id in 0..6 {
                let text: String = (0..1 + next(4)).map(|_| pieces[next(6)].as_str()).collect();
                let shorter = above.shorten(&text);
                let gaps = shorter.map_or(Vec::new(), |shorter| shorter.left_out);
                for gap in &gaps {
                    assert!(shown.iter().any(|shown| shown.contains(&text[gap.clone()])));
                }
                let stays = without(&text, &gaps);
                for whole in &stays {
                    let starts = std::iter::once(0).chain(whole.match_indices('\n').map(|(at, _)| at + 1));
                    let starts: Vec<usize> = starts.collect();
                    for ends in starts.windows(MIN_LINES + 1) {
                        let run = &whole[ends[0]..ends[MIN_LINES]];
                        assert!(!shown.iter().any(|shown| shown.contains(run)) || count(run) < MIN_TOKENS);
                    }
                }
                shown.extend(stays.into_iter().map(str::to_string));
                above.show(&id.to_string(), &text, &gaps, None);
            }
        }
    }
}
