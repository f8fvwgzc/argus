//! Texts from elsewhere made safe to store and to show, times, and ids.

use crate::identity::{hex, random};
use std::time::{SystemTime, UNIX_EPOCH};

/// The longest post, in characters.
pub const POST_CHARS: usize = 4_000;
/// The longest name of a member or a workspace, in characters.
pub const NAME_CHARS: usize = crate::pair::NAME_CHARS;

/// Characters that change the reading direction, hide in a text or cannot be seen: the
/// direction and zero-width marks, the fillers that look like nothing, the variation
/// selectors and the whole block of tags and selectors of plane 14. One list for posts,
/// drafts, the fence, names and paths.
pub(crate) fn is_hidden(c: char) -> bool {
    matches!(c,
        '\u{00ad}' | '\u{034f}' | '\u{061c}' | '\u{115f}' | '\u{1160}' | '\u{17b4}' | '\u{17b5}'
        | '\u{180b}'..='\u{180f}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
        | '\u{2060}'..='\u{206f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' | '\u{feff}'
        | '\u{ffa0}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e0fff}')
}

/// A text of several lines as it is stored: no control characters but the line break, no
/// hidden or direction characters, a tab is a space, no empty lines at its ends.
pub fn clean_text(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '\n' => out.push('\n'),
            '\t' => out.push(' '),
            c if c.is_control() || is_hidden(c) => {}
            c => out.push(c),
        }
    }
    let lines: Vec<&str> = out.lines().map(str::trim_end).collect();
    lines.join("\n").trim_matches('\n').to_string()
}

/// One line of at most `chars` characters, cleaned like a name.
pub fn clean_line(text: &str, chars: usize) -> String {
    let line = crate::pair::clean_name(text, chars);
    line.chars().filter(|c| !is_hidden(*c)).collect()
}

/// Whether `field` may stand in a `note:` line outside a fence: 1 to 200 characters of
/// `A-Z a-z 0-9 . _ / @ + -`.
pub fn field_ok(field: &str) -> bool {
    let allowed = |b: u8| b.is_ascii_alphanumeric() || b"._/@+-".contains(&b);
    (1..=200).contains(&field.len()) && field.bytes().all(allowed)
}

/// A path inside a repository as it is taken from elsewhere: relative, no `..`, one line.
pub(crate) fn clean_path(path: &str) -> Option<String> {
    let path = path.strip_prefix("./").unwrap_or(path);
    let bad = path.is_empty()
        || path.len() > 400
        || path.starts_with('/')
        || path.contains('\\')
        || path.chars().any(|c| c.is_control() || is_hidden(c))
        || path.split('/').any(|part| part == ".." || part.is_empty());
    (!bad).then(|| path.to_string())
}

/// `count` random bytes as hex.
pub(crate) fn random_hex<const N: usize>() -> String {
    hex(&random::<N>())
}

/// Unix seconds as an RFC 3339 time in UTC, for example `2026-12-29T10:15:00Z`.
pub fn rfc3339(unix: i64) -> String {
    let days = unix.div_euclid(86_400);
    let secs = unix.rem_euclid(86_400);
    // Days to a date: Howard Hinnant's `civil_from_days`.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        secs / 3_600,
        secs % 3_600 / 60,
        secs % 60
    )
}

/// Seconds since 1970 of a clock on the wall as day and time, `30 Dec 14:02`, and as the time
/// alone.
pub(crate) fn moment(local: i64) -> (String, String) {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let written = rfc3339(local);
    let part = |from: usize| {
        written
            .get(from..from + 2)
            .and_then(|n| n.parse::<usize>().ok())
            .unwrap_or(1)
    };
    let time = written.get(11..16).unwrap_or_default().to_string();
    let month = MONTHS[(part(5).clamp(1, 12)) - 1];
    (format!("{} {month} {time}", part(8)), time)
}

/// So many seconds this computer's clock is ahead of UTC at `unix`.
#[cfg(unix)]
pub(crate) fn local_offset(unix: i64) -> i64 {
    let at = unix as libc::time_t;
    // SAFETY: `tm` is plain data that `localtime_r` fills in; both pointers are valid for the
    // call, and the result is checked before use.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    let filled = unsafe { !libc::localtime_r(&at, &mut tm).is_null() };
    match filled {
        true => tm.tm_gmtoff as i64,
        false => 0,
    }
}

#[cfg(not(unix))]
pub(crate) fn local_offset(_unix: i64) -> i64 {
    0
}

/// A system time as unix seconds.
pub(crate) fn unix_of(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(since) => i64::try_from(since.as_secs()).unwrap_or(i64::MAX),
        Err(_) => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_keeps_its_lines_and_loses_what_cannot_be_seen() {
        let dirty = "\n one\ttwo\r\n\u{202e}three\u{0007}\u{200b}\u{e0041}  \n\n";
        assert_eq!(clean_text(dirty), " one two\nthree");
        assert_eq!(clean_text("\u{0}\u{1b}[31m"), "[31m");
        assert_eq!(clean_line(" a\nb\u{202e}\u{2066} c ", 60), "a b c");
    }

    #[test]
    fn characters_that_show_nothing_carry_nothing() {
        // Variation selectors (one for each byte of a hidden text), fillers and the blank
        // of the dot patterns: none can be seen, so none is kept.
        let hidden = "\u{e0100}\u{e0153}\u{e01ef}\u{e0fff}\u{fe00}\u{fe0f}\u{034f}\u{115f}\u{1160}\u{17b4}\u{17b5}\
                      \u{180b}\u{180d}\u{180f}\u{2800}\u{3164}\u{ffa0}\u{e0041}\u{200b}";
        assert!(hidden.chars().all(is_hidden));
        assert_eq!(clean_text(&format!("All fine{hidden} here.{hidden}")), "All fine here.");
        assert_eq!(clean_line(&format!("Sar{hidden}aa"), 60), "Saraa");
        assert_eq!(clean_path(&format!("src/a{hidden}.rs")), None);
        // What can be seen stays, in any script.
        for seen in ["naïve", "価格", "Сараа", "a b"] {
            assert_eq!(clean_text(seen), seen);
        }
    }

    #[test]
    fn a_field_is_plain_or_it_is_not_one() {
        for good in ["src/a.rs", "feat/x-1", "bat", "a@b+c_d.e"] {
            assert!(field_ok(good), "{good}");
        }
        let long = "a".repeat(201);
        for bad in ["", "a b", "a\nb", "naïve", "a;b", "$(x)", "a'b", long.as_str()] {
            assert!(!field_ok(bad), "{bad}");
        }
    }

    #[test]
    fn a_path_stays_inside_the_repository() {
        assert_eq!(clean_path("./src/a.rs").as_deref(), Some("src/a.rs"));
        for bad in ["/etc/passwd", "../x", "a/../b", "a//b", "", "a\\b", "a\nb"] {
            assert_eq!(clean_path(bad), None, "{bad}");
        }
    }

    #[test]
    fn times_are_written_as_rfc_3339() {
        assert_eq!(rfc3339(0), "1970-01-01T00:00:00Z");
        assert_eq!(rfc3339(951_782_400), "2000-02-29T00:00:00Z");
        assert_eq!(rfc3339(1_798_539_300), "2026-12-29T10:15:00Z");
        assert_eq!(rfc3339(-1), "1969-12-31T23:59:59Z");
    }
}
