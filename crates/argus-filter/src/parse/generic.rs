//! The fallback for output no parser understands: keep what looks like an error, with
//! a little context, and the end of the log.

use super::pattern;
use crate::format::clip_chars;
use std::collections::{BTreeSet, HashSet};

/// Lines kept from the end: where a tool prints its verdict.
const TAIL_LINES: usize = 40;
/// Lines kept on each side of a line that looks like an error.
const CONTEXT_LINES: usize = 2;
/// Longest line kept, in characters: 40 tail lines of this size stay under the default cap.
const MAX_LINE_CHARS: usize = 240;
/// Lines kept from the end of an [`excerpt`].
const EXCERPT_TAIL: usize = 12;

pattern!(
    ERROR_LIKE,
    r"(?i:\b(?:errors?|fail(?:ed|ure|ures|ing)?|fatal|exception|traceback|panic(?:ked)?|assert(?:ion)?(?:error)?|cannot|can't|could not|couldn't|unable to|not found|no such file|undefined|denied|refused|timed out|timeout|segmentation fault|killed|aborted|unexpected|invalid|truncated|not ok)\b|\berr!)|\b[A-Z]\w*(?:Error|Exception)\b|\b(?:WRONG|MISMATCH(?:ED)?)\b|[✖✕✗✘×❌]"
);
// Not an error, but worth a place among the lines no parser read.
pattern!(
    WARNING_LIKE,
    r"(?i)\b(warn(ing)?s?|skip(ped|s)?|deprecated|not set|ignored|stopp(ed|ing))\b"
);
// The heading pytest puts over what a failing test printed: `____ test_total ____`.
pattern!(TITLE, r"^_{2,} (.+?) _{2,}$");
// "0 errors", "no failures", "# fail 0": a count of nothing is not an error.
pattern!(
    NOTHING_WRONG,
    r"(?i)\b(0|no) (errors?|failures?|failed|problems?)\b|^[\Wℹ]*(fail(ed|ures?|ing)?|errors?)\s*[:=]?\s*0\s*$"
);
// A test may have an error in its name: `✔ answers 404 when it is not found`. That it
// passed, or only that it begins, is none.
pattern!(
    PASSED,
    r"^\s*(?:[✔✓√]|\(pass\) |ok \d+\b|# Subtest: |=== (?:RUN|PAUSE|CONT|NAME)\b|--- PASS:|PASS(?:ED)?\b)|(?:\.\.\. ok|\bPASSED(?:\s+\[\s*\d+%\])?)\s*$"
);
// What a compiler or a linter found need not say that it is an error:
// `./order.go:14:2: missing return`.
pattern!(FOUND_AT, r"^\s*(?:[A-Za-z]:)?[\w./\\@+-]*\.\w+:\d+:\d+: \S");
pattern!(NOTE, r"(?i)\b(?:note|info|hint|help|remark)\b");
// The same, and as tsc and .NET write a place: `src/index.ts(3,7): error TS2322`.
pattern!(
    AT_A_PLACE,
    r"^\s*(?:[A-Za-z]:)?[\w./\\@+-]*\.\w+(?::\d+:\d+|\(\d+,\d+\)): \S"
);

fn looks_like_error(line: &str) -> bool {
    let found = || FOUND_AT.is_match(line) && !WARNING_LIKE.is_match(line) && !NOTE.is_match(line);
    (ERROR_LIKE.is_match(line) || found()) && !NOTHING_WRONG.is_match(line) && !PASSED.is_match(line)
}

/// Three kinds of lines that look like an error: said by a program, found at a place in a
/// file and called an error, only found there.
fn kind(line: &str) -> usize {
    match (AT_A_PLACE.is_match(line), ERROR_LIKE.is_match(line)) {
        (false, _) => 0,
        (true, true) => 1,
        (true, false) => 2,
    }
}

/// Keeps every error-looking line with two lines of context, the last 40 lines and the
/// warnings, in their original order, with a marker where lines were left out. At most
/// `max_bytes`: see [`select`].
pub(crate) fn filter(text: &str, max_bytes: usize) -> String {
    filter_whole(text, max_bytes).0
}

/// [`filter`], and whether every line that looks like an error is in it.
pub(crate) fn filter_whole(text: &str, max_bytes: usize) -> (String, bool) {
    select(text, max_bytes, TAIL_LINES, CONTEXT_LINES)
}

/// Whether a line of `text` looks like an error.
pub(crate) fn has_errors(text: &str) -> bool {
    text.lines().any(looks_like_error)
}

/// Whether the shortened form of an output no parser knows has a line that looks
/// like an error, besides the output's end.
pub fn has_errors_above_its_end(text: &str) -> bool {
    let lines: Vec<&str> = text.lines().collect();
    let above = lines.len().saturating_sub(TAIL_LINES);
    lines[..above].iter().any(|l| looks_like_error(l))
}

/// Lines no parser read, for the end of a result: all of them when they fit in
/// `max_bytes`, else those that look like an error or a warning, each below the title of
/// the test that printed it, and the last ones; and what stands around the errors, when
/// there is room left.
pub(crate) fn excerpt(text: &str, max_bytes: usize) -> String {
    let short_title = |l: &str| TITLE.captures(l).map(|c| format!("__ {} __", &c[1]));
    let text: String = text
        .lines()
        .map(|l| short_title(l).unwrap_or_else(|| l.to_string()) + "\n")
        .collect();
    let text = text.as_str();
    let all: usize = text.lines().map(|l| clip_chars(l, MAX_LINE_CHARS).len() + 1).sum();
    let tail = if all <= max_bytes { usize::MAX } else { EXCERPT_TAIL };
    let room = if all <= max_bytes { usize::MAX } else { max_bytes };
    select(text, room, tail, CONTEXT_LINES).0
}

/// Every line that looks like an error with `context` lines around it, the last `tail`
/// lines and the warnings, each below its title, in at most `max_bytes`; and whether all
/// errors are there. Errors come first, then the end. Of the rest warnings get half: many
/// must not take the lines that say what an error was, nor these the warnings. When not
/// all errors fit the end goes first, in at most half of the room. Then those of a
/// [`kind`] that has few: two failed tests must not be lost behind a linter's 700 remarks.
/// Half of the rest is for the first errors and what stands around them, because the
/// first one is usually the cause of those after it; the other half for the bare lines of
/// the next ones, each text once.
fn select(text: &str, max_bytes: usize, tail: usize, context: usize) -> (String, bool) {
    let lines: Vec<String> = text.lines().map(|l| clip_chars(l.trim_end(), MAX_LINE_CHARS)).collect();
    if lines.iter().all(|l| l.is_empty()) {
        return ("(no output)\n".to_string(), true);
    }
    let n = lines.len();
    let cost = |i: usize| lines[i].len() + 1;
    // Every range taken below can add one marker, and a title above it another one;
    // reserving their room keeps the result under the cap.
    let marker_room = marker(n).len();
    // The title each line stands under.
    let mut under: Vec<Option<usize>> = Vec::with_capacity(n);
    for (i, line) in lines.iter().enumerate() {
        let above = under.last().copied().flatten();
        under.push(if TITLE.is_match(line) { Some(i) } else { above });
    }

    let mut keep: BTreeSet<usize> = BTreeSet::new();
    let mut used = 0usize;
    // Whether the range fits in `room`; when it does it is kept.
    let take = |range: std::ops::Range<usize>, room: usize, keep: &mut BTreeSet<usize>, used: &mut usize| -> bool {
        let title = under[range.start].filter(|t| *t < range.start && !keep.contains(t));
        let markers = marker_room * (1 + usize::from(title.is_some()));
        let new: Vec<usize> = title.into_iter().chain(range).filter(|i| !keep.contains(i)).collect();
        if new.is_empty() {
            return true;
        }
        let bytes: usize = new.iter().map(|&i| cost(i)).sum::<usize>() + markers;
        if used.saturating_add(bytes) > room {
            return false;
        }
        *used += bytes;
        keep.extend(new);
        true
    };
    // As many of `wanted` from the top as fit in `room`, and whether these are all.
    let take_each = |wanted: &[usize], around: usize, room, keep: &mut BTreeSet<usize>, used: &mut usize| {
        let range = |i: usize| i.saturating_sub(around)..(i + around + 1).min(n);
        wanted.iter().all(|&i| take(range(i), room, keep, used))
    };
    let (errors, others): (Vec<usize>, Vec<usize>) = (0..n).partition(|&i| looks_like_error(&lines[i]));
    let warnings: Vec<usize> = others
        .into_iter()
        .filter(|&i| WARNING_LIKE.is_match(&lines[i]))
        .collect();

    let all_errors = take_each(&errors, 0, max_bytes, &mut keep, &mut used);
    if !all_errors {
        (keep, used) = (BTreeSet::new(), 0);
    }
    // The tail, shrunk from the top until it fits.
    let room = if all_errors { max_bytes } else { max_bytes / 2 };
    let mut start = n.saturating_sub(tail);
    while start < n && !take(start..n, room, &mut keep, &mut used) {
        start += 1;
    }
    let half_of = |room: usize, used: usize| used + room.saturating_sub(used) / 2;
    if all_errors {
        take_each(&warnings, 0, half_of(max_bytes, used), &mut keep, &mut used);
    } else {
        let mut kinds: [Vec<usize>; 3] = Default::default();
        for &i in &errors {
            kinds[kind(&lines[i])].push(i);
        }
        kinds.sort_by_key(Vec::len);
        let [least, less, _] = &kinds;
        let room = half_of(max_bytes, used);
        for (wanted, room) in [(least, half_of(room, used)), (less, room), (&errors, max_bytes)] {
            take_each(wanted, context, half_of(room, used), &mut keep, &mut used);
            // The same `AssertionError: ...` below each name says nothing new.
            let mut said: HashSet<&str> = keep.iter().map(|&i| lines[i].trim()).collect();
            let next: Vec<usize> = wanted
                .iter()
                .copied()
                .filter(|&i| said.insert(lines[i].trim()))
                .collect();
            take_each(&next, 0, room, &mut keep, &mut used);
        }
    }
    take_each(&errors, context, max_bytes, &mut keep, &mut used);
    take_each(&warnings, 0, max_bytes, &mut keep, &mut used);

    let mut out = String::new();
    let mut next = 0;
    for &i in &keep {
        if i > next {
            // A marker in place of a few short lines would be longer than they are.
            let gap = marker(i - next);
            if (next..i).map(cost).sum::<usize>() <= gap.len() {
                for line in &lines[next..i] {
                    out.push_str(line);
                    out.push('\n');
                }
            } else {
                out.push_str(&gap);
            }
        }
        out.push_str(&lines[i]);
        out.push('\n');
        next = i + 1;
    }
    if out.is_empty() {
        // Not even the last line fits: say so rather than return nothing.
        out = clip_chars(marker(n).trim_end(), max_bytes.saturating_sub(4)) + "\n";
    }
    (out, all_errors)
}

fn marker(omitted: usize) -> String {
    format!("[... {omitted} lines omitted ...]\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_output_is_kept_whole() {
        let text = "building\nlinking\nld: symbol not found\n";
        assert_eq!(filter(text, 12_000), text);
    }

    #[test]
    fn blank_output_says_so() {
        assert_eq!(filter("", 12_000), "(no output)\n");
        assert_eq!(filter("\n  \n", 12_000), "(no output)\n");
    }

    #[test]
    fn keeps_error_lines_with_context_and_the_last_forty_lines() {
        let mut lines: Vec<String> = (1..=200).map(|i| format!("step {i} ok")).collect();
        lines[9] = "Traceback (most recent call last):".into();
        lines[99] = "make: *** [build] Error 2".into();
        let out = filter(&lines.join("\n"), 12_000);
        let kept: Vec<&str> = out.lines().collect();

        assert_eq!(kept[0], "[... 7 lines omitted ...]");
        assert_eq!(
            &kept[1..6],
            [
                "step 8 ok",
                "step 9 ok",
                "Traceback (most recent call last):",
                "step 11 ok",
                "step 12 ok"
            ]
        );
        assert_eq!(kept[6], "[... 85 lines omitted ...]");
        assert_eq!(
            &kept[7..12],
            [
                "step 98 ok",
                "step 99 ok",
                "make: *** [build] Error 2",
                "step 101 ok",
                "step 102 ok"
            ]
        );
        assert_eq!(kept[12], "[... 58 lines omitted ...]");
        assert_eq!(kept[13], "step 161 ok");
        assert_eq!(kept.len(), 13 + 40);
        assert_eq!(kept[kept.len() - 1], "step 200 ok");
    }

    #[test]
    fn a_marker_never_stands_for_lines_shorter_than_itself() {
        let mut lines: Vec<String> = (1..=100).map(|i| format!("step {i} went on for a while")).collect();
        lines[4] = "error: one".into();
        lines[10] = "1 !== 2".into();
        lines[13] = "error: two".into();
        // Two lines around each: only the short one is left between them.
        lines[7] = "error: three".into();
        let out = filter(&lines.join("\n"), 12_000);
        assert!(
            out.contains("1 !== 2\n") && !out.contains("[... 1 lines omitted ...]"),
            "{out}"
        );
        assert!(out.contains("lines omitted"));
    }

    #[test]
    fn a_count_of_zero_is_not_an_error() {
        assert!(!looks_like_error("0 errors, 0 warnings"));
        assert!(!looks_like_error("Finished with no failures"));
        assert!(looks_like_error("3 errors, 0 warnings"));
        assert!(looks_like_error("FAILED tests/test_a.py"));
        assert!(looks_like_error("✖ 2 problems"));
        assert!(looks_like_error("sh: ruff: command not found"));
        assert!(looks_like_error("npm ERR! code ELIFECYCLE"));
        // A check of one's own says it in capitals; in a sentence the word is no verdict.
        assert!(looks_like_error("WRONG order 60: total 750.00, should be 751.00"));
        assert!(!looks_like_error("nothing is wrong with order 61"));
        assert!(!looks_like_error("compiling terror.c"));
        for line in ["# fail 0", "ℹ fail 0", "failures: 0", "Errors = 0", "  FAILED 0"] {
            assert!(!looks_like_error(line), "{line}");
        }
        for line in [
            "# fail 1",
            "ℹ fail 10",
            "failed 0 of 3 to load",
            "fail 0 is not a count here",
        ] {
            assert!(looks_like_error(line), "{line}");
        }
    }

    #[test]
    fn a_passed_test_about_an_error_is_none() {
        for line in [
            "✔ answers 404 when the order is not found (0.04ms)",
            "  ✓ rejects an invalid coupon",
            "ok 12 - fails on a timeout",
            "    # Subtest: rejects an invalid order",
            "(pass) shop > rejects an invalid order [0.04ms]",
            "=== RUN   TestOrder/timeout",
            "--- PASS: TestNotFound (0.00s)",
            "PASS src/errors.test.ts",
            "test errors::is_denied ... ok",
            "tests/test_errors.py::test_not_found PASSED      [ 50%]",
        ] {
            assert!(!looks_like_error(line), "{line}");
        }
        for line in [
            "not ok 12 - adds up on a timeout",
            "✖ answers 404 when the order is not found (0.04ms)",
            "--- FAIL: TestNotFound (0.00s)",
            "test errors::is_denied ... FAILED",
            "ok, but 3 errors",
        ] {
            assert!(looks_like_error(line), "{line}");
        }
    }

    #[test]
    fn a_failed_test_is_told_among_many_passed_ones_about_errors() {
        let names = [
            "rejects an invalid order",
            "fails on a timeout",
            "answers when it is not found",
        ];
        let mut text = String::from("TAP version 13\n");
        for n in 1..=600 {
            let name = format!("{} {n}", names[n % 3]);
            text.push_str(&format!("# Subtest: {name}\n"));
            text.push_str(&if n == 300 {
                format!("not ok {n} - {name}\n  ---\n  error: |-\n    Expected values to be equal:\n    \n    300 !== 301\n  ...\n")
            } else {
                format!("ok {n} - {name}\n  ---\n  duration_ms: 0.04\n  ...\n")
            });
        }
        text.push_str("# tests 600\n# pass 599\n# fail 1\n");
        let (out, all) = filter_whole(&text, 12_000);
        assert!(all && out.len() < 2_000, "{}", out.len());
        assert!(out.contains("not ok 300 - rejects an invalid order 300\n"), "{out}");
        assert!(out.contains("error: |-\n    Expected values to be equal:\n"), "{out}");
    }

    #[test]
    fn what_was_wrong_with_a_test_stands_beside_its_name() {
        let mut text: String = (1..=90)
            .map(|n| format!("ok {n} - order {n} adds up\n  ---\n  ...\n"))
            .collect();
        text.push_str(
            "not ok 91 - vat\n  ---\n  error: |-\n    Expected values to be equal:\n    \n    36 !== 37\n    \n",
        );
        text.push_str("  code: 'ERR_ASSERTION'\n  name: 'AssertionError'\n  expected: 37\n  actual: 36\n  ...\n");
        text.extend((92..=200).map(|n| format!("ok {n} - order {n} adds up\n  ---\n  ...\n")));
        let out = excerpt(&text, 4_000);
        assert!(out.len() < 1_000, "{}", out.len());
        for line in [
            "not ok 91 - vat",
            "Expected values to be equal:",
            "expected: 37",
            "actual: 36",
        ] {
            assert!(out.contains(line), "{line}: {out}");
        }
    }

    #[test]
    fn what_a_linter_found_at_a_place_is_an_error() {
        for line in [
            "api/order.go:14:2: fmt.Printf format %d has arg s of wrong type string",
            "./main.go:7:1: missing return",
            "src/cart.py:14:80: E501 line too long (96 > 79)",
        ] {
            assert!(looks_like_error(line), "{line}");
        }
        for line in [
            "src/a.c:3:9: warning: unused variable 'x'",
            "src/a.c:3:9: note: declared here",
            "src/a.rs:14:2:let total = 3;",
            "listening on shop.local:80:1",
        ] {
            assert!(!looks_like_error(line), "{line}");
        }
    }

    #[test]
    fn the_name_of_an_exception_is_an_error() {
        for line in [
            "KeyError: 'tax'",
            "java.lang.NullPointerException",
            "TypeError: x is not a function",
        ] {
            assert!(looks_like_error(line), "{line}");
        }
        assert!(!looks_like_error("Terrors of the deep") && !looks_like_error("exceptional"));
    }

    #[test]
    fn no_error_makes_room_for_what_stands_around_another_or_for_a_warning() {
        let failed = |n: usize| {
            let passed: String = (0..6)
                .map(|i| format!("ok {n}.{i} adds up the lines of an order\n"))
                .collect();
            format!("{passed}not ok {n} - total {n}\n  location: 'a.test.js:{n}:3'\n  expected: {n}\n  actual: 0\n")
        };
        let warned: String = (0..40)
            .map(|n| format!("WARN config: SHOP_{n} has no value\n"))
            .collect();
        let many: String = (0..30).map(failed).collect();
        let text = format!("{warned}{many}# pass 180\n# fail 30\n");
        let (out, all) = filter_whole(&text, 6_000);
        assert!(all && out.len() <= 6_000, "{}", out.len());
        for n in 0..30 {
            assert!(out.contains(&format!("not ok {n} - total {n}\n")), "{n}: {out}");
        }
        // Both of the others are there too.
        let shown = |what: &str| out.matches(what).count();
        assert!(shown("WARN config") > 5 && shown("location: ") > 10, "{out}");
        // Of more errors than fit, the end and the first ones.
        let (out, all) = filter_whole(&text, 1_000);
        assert!(!all && out.len() <= 1_000);
        assert!(out.ends_with("# fail 30\n"), "{out}");
    }

    #[test]
    fn of_more_errors_than_fit_the_first_are_told_and_the_next_ones_named() {
        let failed = |n: usize| {
            format!(
                "✖ the lines of order {n} add up (0.31ms)\n  AssertionError [ERR_ASSERTION]: Expected values to be equal:\n\n  {n} !== 3\n\n\
                 {}",
                (0..15).map(|i| format!("      at Test.run (order.test.js:{n}:{i})\n")).collect::<String>()
            )
        };
        let text: String = (0..60).map(failed).collect();
        let (out, all) = filter_whole(&text, 8_000);
        assert!(!all && out.len() <= 8_000, "{}", out.len());
        assert!(out.contains("  0 !== 3\n") && out.contains("  5 !== 3\n"), "{out}");
        let named = (0..60).filter(|n| out.contains(&format!("order {n} add up"))).count();
        assert!(named > 45, "{named}: {out}");
        assert!(out.ends_with("(order.test.js:59:14)\n"), "{out}");
    }

    #[test]
    fn a_few_errors_of_one_kind_are_told_among_many_of_another() {
        let remarks = |n: usize| -> String {
            (0..n)
                .map(|n| format!("app/orders_{n}.rb:12:1: C: Layout/LineLength: Line is too long. [132/120]\n"))
                .collect()
        };
        let steps = |n: usize| -> String { (0..n).map(|n| format!("scenario {n}: pay by card\n")).collect() };
        let failed = "scenario 7: pay by voucher\n  POST /orders\n  FAILED: expected 200 but got 500\n  after 12 ms\n";
        let parsed = "app/cart.rb:9:1: E: Lint/Syntax: unexpected token tRCURLY\n";
        // The remarks of a linter whose exit code counts for nothing, then the tests.
        let text = format!(
            "{}{parsed}{}{}{failed}{}",
            remarks(300),
            remarks(400),
            steps(50),
            steps(60)
        );
        let (out, all) = filter_whole(&text, 12_000);
        assert!(!all && out.len() <= 12_000, "{}", out.len());
        assert!(out.contains(failed) && out.contains(parsed), "{out}");
        assert!(
            out.contains("app/orders_0.rb:12:1") && out.contains("app/orders_50.rb:12:1"),
            "{out}"
        );
        // The other way round: what a compiler found, among many failed tests.
        let tests: String = (0..900)
            .map(|n| format!("scenario {n} FAILED: expected 200 but got 500\n"))
            .collect();
        let types = "src/index.ts(3,7): error TS2322: Type 'string' is not assignable to type 'number'.\n";
        let text = format!("{tests}{types}{tests}{}", steps(60));
        let (out, all) = filter_whole(&text, 12_000);
        assert!(!all && out.len() <= 12_000, "{}", out.len());
        assert!(out.contains(types) && out.contains("scenario 0 FAILED"), "{out}");
    }

    #[test]
    fn stays_under_the_cap_and_prefers_the_tail_then_the_first_errors() {
        let lines: Vec<String> = (1..=5_000)
            .map(|i| format!("error: something went wrong in step {i} of the build, see the log"))
            .collect();
        let text = lines.join("\n");
        for max in [200, 1_000, 4_000, 12_000] {
            let out = filter(&text, max);
            assert!(out.len() <= max, "max {max}: {} bytes", out.len());
            assert!(out.trim_end().ends_with("step 5000 of the build, see the log"));
        }
        let out = filter(&text, 12_000);
        assert!(out.starts_with("error: something went wrong in step 1 of"));
        assert!(out.contains("lines omitted"));
    }

    #[test]
    fn long_lines_are_clipped_and_a_tiny_cap_still_answers() {
        let text = format!("{}\nerror: {}\n", "x".repeat(10), "y".repeat(5_000));
        let out = filter(&text, 12_000);
        assert!(out.len() < 300);
        assert!(out.ends_with("...\n"));
        let tiny = filter(&text, 10);
        assert!(tiny.len() <= 10 && tiny.ends_with('\n'));
    }
}
