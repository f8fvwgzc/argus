//! The source of a starting point: the whole of it when there is room. When
//! there is not, whole lines of it, and for the others the numbers they have in
//! the file, so that who needs them reads just those.

use crate::budget::count;
use crate::near_tables::words;
use argus_core::NodeRec;
use std::cmp::Reverse;
use std::collections::{BTreeMap, BTreeSet};

/// In less room than this no part of a function says enough.
const LEAST_ROOM: usize = 150;
/// The first lines of a symbol, which every part of it has...
const FIRST_LINES: usize = 5;
/// ...and as many when a list of parameters goes on after them.
const LONGEST_HEAD: usize = 15;
/// Lines on each side of one that has a word of the request.
const EACH_SIDE: usize = 6;
/// A gap this small is not worth the line that tells of it.
const SMALL_GAP: usize = 2;
/// Tokens of the line that stands for a gap, at most.
const GAP_COST: usize = 14;
/// Lines with a word of the request that are tried, the best first. A class can
/// have ten thousand of them, and there is room for a few.
const TRIED: usize = 200;

/// The lines of a symbol and their place in its file.
pub(super) struct Source {
    pub file: String,
    pub lines: Vec<String>,
    /// The number of the first of `lines` in the file, from 1.
    pub first: usize,
    /// The number of the line the symbol itself starts on: above it stand its
    /// doc comment and its attributes.
    pub start: usize,
    /// The number of its last line. The index keeps only the beginning of a
    /// long symbol, so `lines` may end before it.
    pub end: usize,
}

impl Source {
    /// The source as the index keeps it: `body`, the beginning of a long one.
    pub fn stored(n: &NodeRec, body: &str) -> Option<Source> {
        let (start, end) = (usize::try_from(n.start_line).ok()?, usize::try_from(n.end_line).ok()?);
        let mut lines: Vec<String> = body.lines().map(str::to_string).collect();
        // It is cut in the middle of a line, and off a character at most.
        if body.len() + 4 > argus_index::BODY_CAP {
            lines.pop();
        }
        lines.truncate((end + 1).saturating_sub(start));
        Some(Source {
            file: n.file_path.clone(),
            lines,
            first: start,
            start,
            end,
        })
    }

    /// All of it as one text, or `None` when its end is not there.
    pub fn whole(&self) -> Option<String> {
        (self.first + self.lines.len() > self.end).then(|| self.lines.join("\n"))
    }

    /// Whether the lines of `other` are all among its own.
    pub fn holds(&self, other: &Source) -> bool {
        self.file == other.file && self.first <= other.start && other.end < self.first + self.lines.len()
    }

    /// All of it, or all but what stands above the symbol, when that fits into
    /// `room` tokens.
    pub fn fitting(&self, room: usize) -> Option<String> {
        // No line is less than a token.
        if self.lines.len() - self.own() > room {
            return None;
        }
        let mut known = vec![0; self.lines.len()];
        [0, self.own()]
            .into_iter()
            .map(|from| self.only(from, self.lines.len()))
            .find(|shown| self.cost(shown, &mut known) <= room)
            .map(|shown| self.text(&shown))
    }

    /// The part of it that says the most in `room` tokens: its first lines and
    /// those around the words of the request, but none of the symbols `inside` it, which
    /// have a source of their own. `None` when that is too little.
    pub fn part(&self, room: usize, said: &BTreeSet<String>, inside: &[&Source]) -> Option<String> {
        let (own, mut known) = (self.own(), vec![0; self.lines.len()]);
        let mut shown = self.only(own, own + self.head());
        let mut cost = self.cost(&shown, &mut known);
        if room < LEAST_ROOM || cost > room {
            return None;
        }
        let is_free = |at: usize| {
            let line = self.first + at;
            inside.iter().all(|s| line < s.first || s.end < line)
        };
        // The beginning of a class says little beside its method that is asked about.
        let mut found = !inside.is_empty();
        let lines = self.by_weight(own, said).into_iter().filter(|at| is_free(*at));
        for at in lines.take(TRIED) {
            let mut more = shown.clone();
            let around = at.saturating_sub(EACH_SIDE).max(own)..(at + EACH_SIDE + 1).min(more.len());
            around.filter(|i| is_free(*i)).for_each(|i| more[i] = true);
            close_small_gaps(&mut more[own..]);
            if self.cost(&more, &mut known) <= room {
                shown = more;
                found = true;
            }
        }
        // Nothing in it has a word of the request: its beginning says the most.
        for at in (own + self.head()..shown.len()).take_while(|_| !found) {
            cost += tokens(&self.lines[at]);
            if cost > room {
                break;
            }
            shown[at] = true;
        }
        Some(self.text(&shown))
    }

    /// Where in `lines` the symbol itself starts.
    fn own(&self) -> usize {
        self.start - self.first
    }

    /// The first lines of the symbol, and all of a longer list of parameters.
    fn head(&self) -> usize {
        let mut open = 0;
        for (i, line) in self.lines[self.own()..].iter().take(LONGEST_HEAD).enumerate() {
            open += line.matches('(').count() as i64 - line.matches(')').count() as i64;
            if open <= 0 && i + 1 >= FIRST_LINES {
                return i + 1;
            }
        }
        FIRST_LINES
    }

    /// Which of the lines are shown when those from `from` up to `to` are.
    fn only(&self, from: usize, to: usize) -> Vec<bool> {
        (0..self.lines.len()).map(|i| (from..to).contains(&i)).collect()
    }

    /// The lines from `own` on that have words of the request, the one with
    /// the rarest words first: a word on every line says nothing about one.
    fn by_weight(&self, own: usize, said: &BTreeSet<String>) -> Vec<usize> {
        let has: Vec<BTreeSet<String>> = self
            .lines
            .iter()
            .map(|line| words(line).into_iter().filter(|w| said.contains(w)).collect())
            .collect();
        let mut on: BTreeMap<&str, usize> = BTreeMap::new();
        for word in has[own..].iter().flatten() {
            *on.entry(word).or_default() += 1;
        }
        // In whole numbers, so that equal weights are equal.
        let weight = |i: usize| -> usize { has[i].iter().map(|w| 10_000 / on[w.as_str()]).sum() };
        let mut lines: Vec<usize> = (own..self.lines.len()).filter(|i| !has[*i].is_empty()).collect();
        lines.sort_by_cached_key(|i| (Reverse(weight(*i)), *i));
        lines
    }

    /// Tokens of the shown lines and of one for each gap. `known` has those of
    /// the lines that were counted before, and 0 for the others.
    fn cost(&self, shown: &[bool], known: &mut [usize]) -> usize {
        let mut cost = self.gaps(shown).len() * GAP_COST;
        for at in (0..shown.len()).filter(|at| shown[*at]) {
            if known[at] == 0 {
                known[at] = tokens(&self.lines[at]);
            }
            cost += known[at];
        }
        cost
    }

    /// The lines that are not shown, as numbers of the file.
    fn gaps(&self, shown: &[bool]) -> Vec<(usize, usize)> {
        let mut gaps: Vec<(usize, usize)> = Vec::new();
        for at in self.first..=self.end {
            if shown.get(at - self.first) == Some(&true) {
                continue;
            }
            match gaps.last_mut() {
                Some((_, to)) if *to + 1 == at => *to = at,
                _ => gaps.push((at, at)),
            }
        }
        gaps
    }

    fn text(&self, shown: &[bool]) -> String {
        let mut out: Vec<(usize, String)> = self
            .lines
            .iter()
            .zip(shown)
            .enumerate()
            .filter(|(_, (_, s))| **s)
            .map(|(i, (line, _))| (self.first + i, line.clone()))
            .collect();
        for (from, to) in self.gaps(shown) {
            let gap = match from == to {
                true => format!("... line {from} not shown"),
                false => format!("... lines {from}-{to} not shown"),
            };
            out.push((from, gap));
        }
        out.sort_by_key(|(at, _)| *at);
        let lines: Vec<String> = out.into_iter().map(|(_, line)| line).collect();
        lines.join("\n")
    }
}

/// Tokens of a line and of its end.
fn tokens(line: &str) -> usize {
    count(line) + 1
}

/// Shows the lines of every gap between two shown ones that is a
/// [`SMALL_GAP`].
fn close_small_gaps(shown: &mut [bool]) {
    let mut last: Option<usize> = None;
    for at in 0..shown.len() {
        if !shown[at] {
            continue;
        }
        if let Some(last) = last.filter(|last| at - last - 1 <= SMALL_GAP) {
            shown[last..at].fill(true);
        }
        last = Some(at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A function of `lines` lines at line 10 of its file, one comment above it.
    fn function(lines: usize) -> Source {
        let body = (2..lines).map(|n| format!("    step_{n}(order)?;"));
        let head = ["/// Does it.".to_string(), "fn run(order: &Order) {".to_string()];
        Source {
            file: "shop/run.rs".to_string(),
            lines: head.into_iter().chain(body).chain(["}".to_string()]).collect(),
            first: 9,
            start: 10,
            end: 9 + lines,
        }
    }

    fn said(words: &str) -> BTreeSet<String> {
        words.split(' ').map(str::to_string).collect()
    }

    #[test]
    fn a_source_that_fits_is_whole() {
        let short = function(6);
        assert_eq!(short.fitting(200), short.whole());
        // A long comment above it goes first, and its numbers stay.
        let mut told = function(6);
        told.lines.splice(
            0..1,
            (1..=9).map(|n| format!("/// Line {n} of a long comment about it.")),
        );
        told.first = 1;
        let without = told.fitting(80).unwrap();
        assert!(
            without.starts_with("... lines 1-9 not shown\nfn run(order: &Order) {\n"),
            "{without}"
        );
        assert!(without.ends_with("step_5(order)?;\n}"), "{without}");
        assert_eq!(told.fitting(30), None);
    }

    #[test]
    fn a_part_has_the_first_lines_and_those_around_the_rarest_word() {
        let mut long = function(200);
        long.lines[101] = "    charge(order, card)?;".to_string();
        let part = long.part(200, &said("order card"), &[]).unwrap();
        let first = "... line 9 not shown\nfn run(order: &Order) {\n    step_2(order)?;\n    step_3(order)?;\n";
        assert!(part.starts_with(first), "{part}");
        let around = "    step_5(order)?;\n... lines 15-102 not shown\n    step_94(order)?;\n";
        assert!(part.contains(around), "{part}");
        assert!(
            part.contains("    step_100(order)?;\n    charge(order, card)?;\n"),
            "{part}"
        );
        assert!(part.ends_with("-209 not shown"), "{part}");
        assert!(count(&part) <= 200, "{}", count(&part));
        assert_eq!(long.part(200, &said("order card"), &[]), Some(part));
    }

    #[test]
    fn without_a_word_of_the_request_the_beginning_is_shown() {
        let part = function(200).part(200, &said("invoice"), &[]).unwrap();
        assert_eq!(part.matches("not shown").count(), 2, "{part}");
        assert!(part.contains("step_12(order)?;\n    step_13"), "{part}");
    }

    #[test]
    fn a_long_list_of_parameters_is_not_cut() {
        let mut long = function(200);
        let parameters = (1..=8).map(|n| format!("    parameter_{n}: usize,"));
        let head = ["fn run(".to_string()]
            .into_iter()
            .chain(parameters)
            .chain([") {".to_string()]);
        long.lines.splice(1..2, head);
        long.lines[150] = "    charge(card)?;".to_string();
        long.end += 9;
        let part = long.part(250, &said("card"), &[]).unwrap();
        assert!(
            part.contains("    parameter_8: usize,\n) {\n... lines 20-152 not shown\n"),
            "{part}"
        );
    }

    #[test]
    fn the_lines_of_what_has_a_source_of_its_own_are_left_out() {
        let mut long = function(200);
        for at in [60, 100] {
            long.lines[at] = "    charge(card)?;".to_string();
        }
        // Lines 105 to 120 of the file, with one of the two calls.
        let mut inner = function(5);
        (inner.first, inner.start, inner.end) = (105, 105, 120);
        let part = long.part(400, &said("card"), &[&inner]).unwrap();
        assert_eq!(part.matches("charge(card)?;").count(), 1, "{part}");
        assert!(
            part.contains("    step_66(order)?;\n... lines 76-209 not shown"),
            "{part}"
        );
        // Without a word elsewhere its first lines are enough.
        let part = long.part(400, &said("invoice"), &[&inner]).unwrap();
        assert_eq!(part.lines().count(), 7, "{part}");
    }

    #[test]
    fn little_room_gives_nothing_and_a_cut_source_is_not_whole() {
        assert_eq!(function(200).part(LEAST_ROOM - 1, &said("order"), &[]), None);
        let mut cut = function(20);
        cut.lines.truncate(12);
        assert_eq!(cut.whole(), None);
        let text = cut.fitting(1000).unwrap();
        assert!(text.ends_with("step_11(order)?;\n... lines 21-29 not shown"), "{text}");
    }

    #[test]
    fn what_lies_inside_another_source_is_known() {
        let (outer, mut inner) = (function(20), function(5));
        (inner.first, inner.start, inner.end) = (12, 13, 17);
        assert!(outer.holds(&inner) && !inner.holds(&outer));
        (inner.start, inner.end) = (28, 30);
        assert!(!outer.holds(&inner));
    }

    #[test]
    fn a_gap_of_a_line_or_two_is_shown() {
        let mut shown = [true, false, false, true, false, false, false, true, false];
        close_small_gaps(&mut shown);
        assert_eq!(shown, [true, true, true, true, false, false, false, true, false]);
    }
}
