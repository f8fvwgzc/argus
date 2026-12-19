//! Small helpers: clocks, cuts, dates, and pages of long texts.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// What one tool answer may hold: about 8,000 tokens of code.
pub(crate) const PAGE_BYTES: usize = 28_000;
/// A line longer than this is cut: minified code would fill a page alone.
const LINE_CHARS: usize = 1_000;

/// Unix milliseconds now.
pub(crate) fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as i64)
}

/// An id nobody can guess from the review it names: 16 hex characters.
pub(crate) fn new_id(seed: &str) -> String {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    // The standard library seeds each `RandomState` from the system's random source.
    let random = std::hash::BuildHasher::hash_one(&std::collections::hash_map::RandomState::new(), seed);
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let id = argus_core::stable_id(&[seed, &random.to_string(), &nanos.to_string(), &count.to_string()]);
    id.chars().take(16).collect()
}

/// `s` cut to at most `max` characters; a cut text ends with `…`.
pub(crate) fn cut(s: &str, max: usize) -> String {
    match s.char_indices().nth(max) {
        None => s.to_string(),
        Some(_) => s.chars().take(max.saturating_sub(1)).chain(['…']).collect(),
    }
}

/// `s` on one line, cut to `max` characters.
pub(crate) fn one_line(s: &str, max: usize) -> String {
    cut(&s.split_whitespace().collect::<Vec<_>>().join(" "), max)
}

/// `1 file`, `3 files`.
pub(crate) fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

/// `2026-11-20T14:19:06Z` as unix seconds; 0 when it is not such a time.
pub(crate) fn iso_secs(s: &str) -> i64 {
    let num = |from: usize, to: usize| s.get(from..to).and_then(|t| t.parse::<i64>().ok());
    let fields = (num(0, 4), num(5, 7), num(8, 10), num(11, 13), num(14, 16), num(17, 19));
    let (Some(y), Some(m), Some(d), Some(h), Some(mi), Some(sec)) = fields else {
        return 0;
    };
    // Days since 1970-01-01 of a Gregorian date, with the year starting in March.
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let year = y - era * 400;
    let day = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let days = era * 146_097 + year * 365 + year / 4 - year / 100 + day - 719_468;
    days * 86_400 + h * 3600 + mi * 60 + sec
}

/// Part of a long text, by whole lines.
pub(crate) struct Page {
    pub text: String,
    /// The first and last line shown, counted from 1. Nothing shown: `last` < `first`.
    pub first: usize,
    pub last: usize,
    pub total: usize,
}

/// The lines from `from` (counted from 1) that fit in `budget` bytes, at least one.
pub(crate) fn page<S: AsRef<str>>(lines: &[S], from: usize, budget: usize) -> Page {
    let first = from.max(1);
    let mut text = String::new();
    let mut last = first - 1;
    for line in lines.iter().skip(first - 1) {
        let line = clip(line.as_ref());
        if last >= first && text.len() + line.len() + 1 > budget {
            break;
        }
        text.push_str(&line);
        text.push('\n');
        last += 1;
    }
    Page {
        text,
        first,
        last,
        total: lines.len(),
    }
}

/// A line cut to [`LINE_CHARS`], saying how long it is.
fn clip(line: &str) -> String {
    if line.len() <= LINE_CHARS {
        return line.to_string();
    }
    let total = line.chars().count();
    if total <= LINE_CHARS {
        return line.to_string();
    }
    let head: String = line.chars().take(LINE_CHARS).collect();
    format!("{head}… [line cut: {total} characters]")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuts_and_counts() {
        assert_eq!(cut("añb", 3), "añb");
        assert_eq!(cut("añbc", 3), "añ…");
        assert_eq!(one_line(" a\n b\tc ", 20), "a b c");
        assert_eq!(
            (plural(1, "file"), plural(0, "file")),
            ("1 file".into(), "0 files".into())
        );
    }

    #[test]
    fn iso_times() {
        assert_eq!(iso_secs("1970-01-02T00:00:01Z"), 86_401);
        assert_eq!(iso_secs("2026-01-01T00:00:00Z"), 1_767_225_600);
        assert_eq!(iso_secs("yesterday"), 0);
        assert_eq!(iso_secs(""), 0);
    }

    #[test]
    fn ids_differ() {
        let (a, b) = (new_id("x"), new_id("x"));
        assert_eq!(a.len(), 16);
        assert_ne!(a, b);
    }

    #[test]
    fn a_page_holds_whole_lines_and_always_one() {
        let lines = ["aaaa", "bbbb", "cccc"];
        let p = page(&lines, 1, 10);
        assert_eq!((p.text.as_str(), p.first, p.last, p.total), ("aaaa\nbbbb\n", 1, 2, 3));
        let p = page(&lines, 3, 1);
        assert_eq!((p.text.as_str(), p.last), ("cccc\n", 3));
        let p = page(&lines, 9, 10);
        assert!(p.text.is_empty() && p.last < p.first);
        let long = "x".repeat(5000);
        assert!(page(&[long], 1, 100).text.ends_with("[line cut: 5000 characters]\n"));
    }
}
