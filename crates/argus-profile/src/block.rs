//! The short text an agent gets from a profile.

use crate::map::{Change, LineShare, Mapped, SymbolShare};
use crate::profile::Unit;
use argus_core::kind;
use std::fmt::{self, Write};

/// Under this many samples a share says too little: with 200, a share of 30% is
/// good to about 6 points.
const FEWEST_SAMPLES: u64 = 200;
const MOST_FUNCTIONS: usize = 5;
const SMALLEST_SHARE: f64 = 0.03;
/// Functions are listed until they hold this much of the own time.
const ENOUGH: f64 = 0.85;
/// A line is named when it holds this much of its function.
const HOT_LINE: f64 = 0.25;
/// Share of samples without a function name above which nothing is said.
const MOST_UNNAMED: f64 = 0.3;
const LONGEST_SOURCE: usize = 30;
const LONGEST_LINE: usize = 90;

/// Why a profile gives no text. Shown, it is a sentence for a person.
#[derive(Debug, Clone, PartialEq)]
pub enum Silence {
    FewSamples {
        samples: u64,
        sampled: bool,
    },
    NoOwnCode,
    /// The share of the weight that has no function name.
    Unnamed(f64),
    NotTied,
    Changed,
    /// The files were written after the recording: nothing says whether the code
    /// is still the one that was measured.
    WrittenSince,
    AllSmall,
    /// The text needs more than this many tokens.
    TooLong(usize),
}

impl Silence {
    /// A short name that stays the same, to count the reasons by.
    pub fn key(&self) -> &'static str {
        match self {
            Silence::FewSamples { .. } => "few_samples",
            Silence::NoOwnCode => "no_own_code",
            Silence::Unnamed(_) => "no_names",
            Silence::NotTied => "not_tied",
            Silence::Changed => "changed",
            Silence::WrittenSince => "written_since",
            Silence::AllSmall => "all_small",
            Silence::TooLong(_) => "too_long",
        }
    }
}

impl fmt::Display for Silence {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        match self {
            Silence::FewSamples { samples, sampled } => {
                let what = if *sampled { "samples" } else { "stretches of time" };
                write!(
                    f,
                    "The profile has {samples} {what}; at least {FEWEST_SAMPLES} are needed."
                )
            }
            Silence::NoOwnCode => f.write_str("No sample of this profile is in the code of this repository."),
            Silence::Unnamed(share) => write!(f, "{} of the profile has no function names.", percent(*share)),
            Silence::NotTied => {
                f.write_str("Less than half of the time in the repository's own code could be tied to its functions.")
            }
            Silence::Changed => {
                f.write_str("More than half of the code that was measured has changed since the recording.")
            }
            Silence::WrittenSince => f.write_str(
                "The files with more than half of the code that was measured were written after the recording, so it \
                 is not known whether that is still the code that was measured.",
            ),
            Silence::AllSmall => write!(
                f,
                "No function of this repository holds {} of the profile.",
                percent(SMALLEST_SHARE)
            ),
            Silence::TooLong(most) => write!(f, "The text does not fit into {most} tokens."),
        }
    }
}

/// The text about a profile for an agent, of at most about `max_tokens`, or
/// `None` when the profile does not carry one. Whether the request is about speed
/// ([`crate::about_speed`]) and whether the profile is too old is for the caller
/// to decide.
pub fn block(mapped: &Mapped, max_tokens: usize) -> Option<String> {
    block_or_reason(mapped, max_tokens).ok()
}

/// As [`block`], with the reason when there is no text.
pub fn block_or_reason(mapped: &Mapped, max_tokens: usize) -> Result<String, Silence> {
    if mapped.samples < FEWEST_SAMPLES {
        return Err(Silence::FewSamples {
            samples: mapped.samples,
            sampled: mapped.sampled,
        });
    }
    if mapped.total <= 0.0 || mapped.own <= 0.0 {
        return Err(Silence::NoOwnCode);
    }
    if mapped.unnamed > MOST_UNNAMED * mapped.total {
        return Err(Silence::Unnamed(mapped.unnamed / mapped.total));
    }
    if mapped.mapped < 0.5 * mapped.own {
        return Err(Silence::NotTied);
    }
    let unchanged: f64 = mapped.symbols.iter().filter(|s| is_current(s)).map(|s| s.here).sum();
    if unchanged < 0.5 * mapped.own {
        let is_other = |s: &&SymbolShare| matches!(s.change, Change::Changed | Change::Gone);
        let changed: f64 = mapped.symbols.iter().filter(is_other).map(|s| s.here).sum();
        return Err(match changed > 0.5 * mapped.own {
            true => Silence::Changed,
            false => Silence::WrittenSince,
        });
    }
    let mut rows: Vec<&SymbolShare> = Vec::new();
    let mut covered = 0.0;
    for symbol in &mapped.symbols {
        if rows.len() == MOST_FUNCTIONS || symbol.here < SMALLEST_SHARE * mapped.total || covered >= ENOUGH * mapped.own
        {
            break;
        }
        covered += symbol.here;
        rows.push(symbol);
    }
    if rows.is_empty() {
        return Err(Silence::AllSmall);
    }
    let fits = |text: &String| estimate_tokens(text) <= max_tokens;
    // First without the source, then without the way, then with fewer functions.
    let mut forms = vec![write(mapped, &rows, true, true)];
    for n in (1..=rows.len()).rev() {
        forms.push(write(mapped, &rows[..n], true, false));
        forms.push(write(mapped, &rows[..n], false, false));
    }
    forms.into_iter().find(fits).ok_or(Silence::TooLong(max_tokens))
}

/// True when the text of the symbol is, as far as known, the one that was measured.
fn is_current(symbol: &SymbolShare) -> bool {
    matches!(symbol.change, Change::Same | Change::Unknown)
}

fn write(mapped: &Mapped, rows: &[&SymbolShare], with_way: bool, with_source: bool) -> String {
    let mut out = String::new();
    // Writing to a string cannot fail.
    let _ = writeln!(
        out,
        "## Measured: where the {} goes",
        if mapped.unit == Unit::Bytes { "memory" } else { "time" }
    );
    let _ = writeln!(out, "{}", head(mapped, rows));
    for (i, row) in rows.iter().enumerate() {
        let _ = writeln!(out, "{}. {}", i + 1, describe(mapped, row));
    }
    if with_way && mapped.way.len() > 2 {
        let way = &mapped.way;
        let way = if way.len() <= 7 {
            way.join(" > ")
        } else {
            format!("{} > ... > {}", way[..2].join(" > "), way[way.len() - 4..].join(" > "))
        };
        let _ = writeln!(out, "Way to 1: {way}");
    }
    let share = |weight: f64| (weight / mapped.total).max(0.0);
    let listed: f64 = rows.iter().map(|r| r.here).sum();
    let _ = write!(
        out,
        "The rest of the repository's own functions: {} together.",
        percent(share(mapped.mapped - listed))
    );
    let (unplaced, outside) = (share(mapped.own - mapped.mapped), share(mapped.total - mapped.own));
    if unplaced >= 0.01 {
        let _ = write!(out, " Own code that fits no function: {}.", percent(unplaced));
    }
    if outside >= 0.01 {
        let _ = write!(out, " Outside of own code: {}.", percent(outside));
    }
    let first = rows[0];
    let source = &mapped.source;
    let short = !source.is_empty() && source.len() <= LONGEST_SOURCE && first.kind != kind::MODULE;
    if with_source && short && is_current(first) && !source.iter().any(|l| l.contains("```")) {
        let _ = write!(out, "\nSource of 1:\n```\n{}\n```", source.join("\n"));
    }
    out
}

/// Which recording this is and what a share means.
fn head(mapped: &Mapped, rows: &[&SymbolShare]) -> String {
    let title: String = mapped
        .title
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(80)
        .collect();
    let mut out = match title.trim() {
        "" => "From a profile".to_string(),
        title => format!("From the profile \"{title}\""),
    };
    if let Some(at) = mapped.recorded_at {
        let _ = write!(out, ", recorded {}", date(at));
        if mapped.time_of_file {
            out.push_str(" or before (the time of its file; it does not say itself)");
        }
    }
    out.push_str(". ");
    if !matches!(mapped.measure.as_str(), "" | "cpu" | "wall" | "samples" | "time") {
        let _ = write!(out, "Measured was {}. ", mapped.measure.escape_debug());
    }
    let samples = thousands(mapped.samples);
    let of = match (mapped.unit, mapped.sampled) {
        (Unit::Samples, true) => format!("of all {samples} samples"),
        (Unit::Nanoseconds, true) => format!("of the recorded time ({samples} samples)"),
        (Unit::Bytes, _) => "of all bytes".to_string(),
        (Unit::Count, _) => "of everything counted".to_string(),
        (_, false) => "of the recorded time".to_string(),
    };
    let _ = write!(out, "A share is {of} and counts library code a function calls itself. ");
    if rows.iter().any(|r| r.change == Change::Unknown) {
        out.push_str("It is not known if the code changed since. ");
    }
    out.push_str("One run; measure again with the same command after a change.");
    out
}

/// One function: where it is, its share, and what is known about it.
fn describe(mapped: &Mapped, row: &SymbolShare) -> String {
    let share = |weight: f64| percent(weight / mapped.total);
    let mut out = if row.kind == kind::MODULE {
        format!("{} (top level): {}", row.path, share(row.here))
    } else {
        format!(
            "{}:{}-{} {}: {}",
            row.path,
            row.start_line,
            row.end_line,
            row.name,
            share(row.here)
        )
    };
    out.push_str(match row.change {
        Change::Same | Change::Unknown => "",
        Change::Maybe => " (the file was written after the recording: this share may be of older code)",
        Change::Changed => " (changed since the recording: this share is of the older code)",
        Change::Gone => " (no longer there under this name: this share is of the older code)",
    });
    let mut more: Vec<String> = Vec::new();
    if is_current(row) && row.outside >= HOT_LINE * row.here {
        more.push(match &row.inlined {
            Some(f) => format!(
                "probably {} of it inside {} ({}:{}-{}), inlined by the engine{}",
                share(f.weight),
                f.name,
                f.path,
                f.start_line,
                f.end_line,
                quoted(&f.hottest).map_or(String::new(), |q| format!(", at line {q}"))
            ),
            None => "part of it in functions the engine inlined into it".to_string(),
        });
    }
    let callees: Vec<_> = row
        .library
        .iter()
        .take(2)
        .filter(|l| l.weight >= 0.15 * row.here && !l.name.starts_with("0x"))
        .collect();
    if !callees.is_empty() {
        let sum: f64 = callees.iter().map(|l| l.weight).sum();
        let names: Vec<String> = callees
            .iter()
            .map(|l| format!("{} {}", l.name, share(l.weight)))
            .collect();
        more.push(format!(
            "{} in {}",
            if sum > 0.5 * row.here { "most of it" } else { "of it" },
            names.join(", ")
        ));
    }
    let hot = row
        .lines
        .first()
        .filter(|l| is_current(row) && l.weight >= HOT_LINE * row.here && !is_header(row, l));
    if let Some(line) = hot.and_then(quoted) {
        more.push(format!("hottest line {line}"));
    }
    let callers: Vec<_> = row
        .callers
        .iter()
        .take(2)
        .filter(|c| c.weight >= 0.2 * row.here)
        .collect();
    if !callers.is_empty() {
        let name = |c: &crate::map::Share| match callers.len() {
            1 => c.name.clone(),
            _ => format!("{} {}", c.name, share(c.weight)),
        };
        more.push(format!(
            "reached from {}",
            callers.iter().map(|c| name(c)).collect::<Vec<_>>().join(", ")
        ));
    }
    for part in more {
        out.push_str("; ");
        out.push_str(&part);
    }
    out
}

/// The line that names the function: some profilers give it for the whole function.
fn is_header(row: &SymbolShare, line: &LineShare) -> bool {
    let name = row.qualified_name.rsplit('.').next().unwrap_or_default();
    let keyword = |w: &str| matches!(w, "def" | "fn" | "func" | "function" | "fun" | "sub" | "class");
    let mut words = line.text.split(|c: char| !(c.is_alphanumeric() || c == '_'));
    row.kind != kind::MODULE
        && (line.line <= row.start_line || words.any(keyword) && crate::code::has_word(&line.text, name))
}

/// `12: ` and the text of a line in backticks, or `None` when the text is not known.
fn quoted(line: &LineShare) -> Option<String> {
    let text = line.text.trim();
    if text.is_empty() {
        return None;
    }
    let mut cut: String = text.chars().take(LONGEST_LINE).collect();
    if cut.len() < text.len() {
        cut.push('\u{2026}');
    }
    Some(format!("{}: `{cut}`", line.line))
}

fn percent(share: f64) -> String {
    if share > 0.0 && share < 0.01 {
        return "under 1%".into();
    }
    format!("{}%", (100.0 * share).round())
}

fn thousands(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// `2026-12-20`, in UTC.
fn date(milliseconds: i64) -> String {
    // Howard Hinnant's `civil_from_days`: years that begin in March, in eras of 400 years.
    let days = milliseconds.div_euclid(86_400_000) + 719_468;
    let era = days.div_euclid(146_097);
    let day_of_era = days.rem_euclid(146_097);
    let year_of_era = (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let (month, next_year) = if month < 10 { (month + 3, 0) } else { (month - 9, 1) };
    format!("{:04}-{month:02}-{day:02}", year_of_era + era * 400 + next_year)
}

/// About how many tokens a text has, meant to be a little too high: a caller that
/// must be exact counts with the encoder of its model.
///
/// A word is one token for each six letters that were begun, a number one for
/// each three digits, and other signs one for each two that stand together. On
/// 21 texts of this module and 201 pieces of source code this was 5 to 54 percent
/// above the count of o200k, the encoding of OpenAI's models, and never below.
pub fn estimate_tokens(text: &str) -> usize {
    let mut tokens = 0;
    let mut rest = text.chars().peekable();
    while let Some(c) = rest.next() {
        let mut run = 1usize;
        let mut same = |kind: fn(&char) -> bool| {
            while rest.next_if(kind).is_some() {
                run += 1;
            }
            run
        };
        tokens += if c.is_ascii_alphabetic() {
            same(char::is_ascii_alphabetic).div_ceil(6)
        } else if c.is_ascii_digit() {
            same(char::is_ascii_digit).div_ceil(3)
        } else if c == ' ' {
            // One space belongs to the word behind it.
            usize::from(same(|c| *c == ' ') > 1)
        } else if c.is_ascii() {
            same(|c| c.is_ascii() && !c.is_ascii_alphanumeric() && *c != ' ').div_ceil(2)
        } else {
            c.len_utf8().min(3)
        };
    }
    tokens
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_helpers() {
        assert_eq!(
            [0, 999, 1000, 24_874, 1_234_567].map(thousands),
            ["0", "999", "1,000", "24,874", "1,234,567"]
        );
        assert_eq!(
            [0.0, 0.004, 0.0149, 0.285, 1.0].map(percent),
            ["0%", "under 1%", "1%", "28%", "100%"]
        );
        let days = [
            (0, "1970-01-01"),
            (1_709_164_800_000, "2024-02-29"),
            (1_796_428_799_999, "2026-12-04"),
            (-1, "1969-12-31"),
        ];
        for (milliseconds, expected) in days {
            assert_eq!(date(milliseconds), expected);
        }
        date(i64::MAX);
        date(i64::MIN);
    }

    #[test]
    fn tokens_are_estimated_from_above() {
        // The exact counts of o200k are 0, 2, 6, 8 and 5.
        for (text, expected) in [
            ("", 0),
            ("hello world", 2),
            ("1. shop.py:4", 7),
            ("total += line.price * line.count;", 10),
            ("    return sum(rows)", 6),
        ] {
            assert_eq!(estimate_tokens(text), expected, "{text}");
        }
        assert!(estimate_tokens("\u{4e2d}\u{6587}") >= 2);
    }
}
