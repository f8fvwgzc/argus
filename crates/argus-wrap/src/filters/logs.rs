//! Logs: entries that say the same with other numbers are shown a few times and
//! counted.

use super::Short;
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::Range;
use std::sync::LazyLock;

/// A time at the start of a line or in it.
const TIMES: &str = r"\d{4}[-/]\d{2}[-/]\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2}(?:[.,]\d+)?)?(?:Z|[+-]\d{2}:?\d{2})?)?|\b\d{2}:\d{2}:\d{2}(?:[.,]\d+)?|\b(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) +\d{1,2}\b";

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("the pattern is a valid regex")
}

static TIME: LazyLock<Regex> = LazyLock::new(|| regex(TIMES));

/// What docker compose and kubectl write in front of a line to say where it is
/// from, and a time after that.
static START: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"^([\w.-]+\s+\| ?|\[pod/\S+\] )?((?:{TIMES}) ?)?")));

/// Names and amounts that change from one line to the next: a UUID, a long hex
/// number, any other number.
static VARIES: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}|\b(?:0x)?[0-9a-f]*\d[0-9a-f]{7,}\b|\d+(?:\.\d+)?")
});

/// A line that says something went wrong. But for `err`, a level in a few letters
/// counts only in capitals (`[12:00:00 WRN]`, `[E]`), as does the `W1221` klog starts
/// a warning with.
static WRONG: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)error|\b(?:err|eror)\b|warn|fail|exception|panic|fatal|critical|denied|refused|timed? ?out|traceback|\bE\d{3,}|not ok|cannot|unable|unhealthy|killed|abort|[✖✕✗✘❌]|(?-i:\b(?:WRN|FTL|PNC|CRT|CRIT|SEVERE|ALERT|EMERG)\b|\bW\d{4}\b|\[[CEFW][\] ])",
    )
});

/// What looks like that and says that nothing did: `"error":null`, `failed=0`, Go's
/// `err=<nil>`. The first form only when its value ends there, see [`VALUE_ENDS`].
static NOTHING_WRONG: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r#"(?i)("?\b\w*(?:err|errors?|exceptions?|failed|failures?|warnings?)"?(?:\s*[:=]\s*|\s+)(?:null|nil|none|undefined|"?<nil>"?|false|0(?:\.0+)?|""|\{\}|\[\]))|\b(?:0|no) (?:err(?:ors?)?|failures?|failed|warnings?)\b"#,
    )
});

/// What comes after a value: the end of its part, or the next name with a value.
/// `ERROR: 0 of 5 replicas are ready` goes on in words.
static VALUE_ENDS: LazyLock<Regex> = LazyLock::new(|| regex(r#"^(?:\s*(?:[,;|)}\]]|$)|\s+[\w."-]+[=:])"#));

/// A line without what [`NOTHING_WRONG`] finds in it.
fn without_nothing_wrong(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut at = 0;
    for found in NOTHING_WRONG.captures_iter(line) {
        let Some(all) = found.get(0) else { continue };
        if found.get(1).is_none() || VALUE_ENDS.is_match(&line[all.end()..]) {
            out.push_str(&line[at..all.start()]);
            at = all.end();
        }
    }
    out.push_str(&line[at..]);
    out
}

/// A line of a stack: `File "x.py", line 3, in f`, `at f (x.js:3:5)`, `x.go:12 +0x1d`.
static FRAME: LazyLock<Regex> = LazyLock::new(|| {
    regex(r#"^\s+(?:File "[^"]*", line \d+|at \S|from \S+:\d+:in |\S+\.go:\d+|\.\.\. \d+ more|#\d+ \S)"#)
});

/// Entries alike are all shown up to this many.
const ALIKE: usize = 7;
/// Of more than that the first two and the last one are.
const SHOWN: usize = 3;
/// A number with at most this many different values among entries that are alike
/// says something: a status, an exit code, how many of three are ready. An entry
/// with another value there is not like the others.
const FEW: usize = 20;
/// Lines an entry can have.
const LONGEST: usize = 500;

const TRACEBACK: &str = "Traceback (most recent call last)";

/// A line read from where it says something.
struct Line<'a> {
    /// The container it is from.
    source: &'a str,
    /// It has a time of its own.
    timed: bool,
    body: &'a str,
    /// Blanks in front of the body; a tab is as good as four.
    indent: usize,
}

impl<'a> Line<'a> {
    fn read(line: &'a str) -> Line<'a> {
        let start = START.captures(line);
        let part = |k: usize| start.as_ref().and_then(|c| c.get(k)).map_or("", |m| m.as_str());
        let (source, time) = (part(1), part(2));
        let body = &line[source.len() + time.len()..];
        let blanks = body.chars().take_while(|c| c.is_whitespace());
        Line {
            source,
            timed: !time.is_empty(),
            body,
            indent: blanks.map(|c| if c == '\t' { 4 } else { 1 }).sum(),
        }
    }

    fn is_blank(&self) -> bool {
        self.body.trim().is_empty()
    }
}

/// The lines of a log, read as entries: a line with the indented ones below it,
/// and all of what a program prints when it crashes. What belongs together is
/// shown together or left out together.
struct Entries<'a> {
    lines: Vec<Line<'a>>,
}

impl<'a> Entries<'a> {
    fn starts(&self, at: usize, limit: usize, with: &[&str]) -> bool {
        at < limit && with.iter().any(|w| self.lines[at].body.starts_with(w))
    }

    fn is_traceback(&self, at: usize, limit: usize) -> bool {
        at < limit && self.lines[at].body.contains(TRACEBACK)
    }

    /// The first line from `at` on that is not blank.
    fn after_blank(&self, mut at: usize, limit: usize) -> usize {
        while at < limit && self.lines[at].is_blank() {
            at += 1;
        }
        at
    }

    /// The first blank line from `at` on.
    fn block(&self, mut at: usize, limit: usize) -> usize {
        while at < limit && !self.lines[at].is_blank() {
            at += 1;
        }
        at
    }

    /// The end of line `at` with the lines after it that are indented below it.
    fn with_details(&self, at: usize, limit: usize) -> usize {
        let first = &self.lines[at];
        let mut in_stack = first.body.contains(TRACEBACK);
        let mut end = at + 1;
        while end < limit {
            let next = &self.lines[end];
            in_stack |= FRAME.is_match(next.body);
            let below = next.indent >= first.indent + 2 && !next.is_blank() && next.source == first.source;
            // A logger may indent a line by the length of its level: after a
            // time of its own only a line of a stack belongs to the one before.
            if !below || (next.timed && !in_stack) {
                break;
            }
            end += 1;
        }
        end
    }

    /// The end of Python's traceback at `at`: the error is the line after the
    /// stack, and one that was raised while another was handled comes with that.
    fn traceback(&self, at: usize, limit: usize) -> usize {
        let mut end = self.with_details(at, limit);
        loop {
            if end < limit && !self.lines[end].is_blank() {
                end = self.with_details(end, limit);
            }
            let link = self.after_blank(end, limit);
            let next = self.after_blank(link + 1, limit);
            let linked = self.starts(
                link,
                limit,
                &[
                    "During handling of the above exception",
                    "The above exception was the direct cause",
                ],
            );
            if !(linked && self.is_traceback(next, limit)) {
                return end;
            }
            end = self.with_details(next, limit);
        }
    }

    /// Where the entry that starts at `from` ends.
    fn end(&self, from: usize) -> usize {
        let limit = (from + LONGEST).min(self.lines.len());
        let first = &self.lines[from];
        let mut end = self.with_details(from, limit);
        if self.is_traceback(from, limit) {
            end = self.traceback(from, limit);
        } else if self.is_traceback(end, limit) && self.lines[end].source == first.source && WRONG.is_match(first.body)
        {
            // `logger.exception("...")`: a line, and the traceback below it.
            end = self.traceback(end, limit);
        } else if self.starts(from, limit, &["panic: ", "fatal error: ", "goroutine "]) {
            // Go: the stacks of its goroutines, each up to a blank line.
            end = self.block(from, limit);
            loop {
                let next = self.after_blank(end, limit);
                if !self.starts(next, limit, &["goroutine "]) {
                    break;
                }
                end = self.block(next, limit);
            }
        } else if first.body.starts_with("thread '") && first.body.contains(" panicked at ") {
            // Rust: the message is on the next line.
            if end < limit && !self.lines[end].is_blank() {
                end = self.with_details(end, limit);
            }
            while self.starts(end, limit, &["note: ", "stack backtrace:"]) {
                end = self.with_details(end, limit);
            }
        } else {
            // Java: what it was caused by. Others: the brackets that close an object.
            let closes = |at: usize| {
                let body = self.lines[at].body.trim();
                !body.is_empty() && body.chars().all(|c| ")]},;".contains(c))
            };
            while end > from + 1 && end < limit && (self.starts(end, limit, &["Caused by: "]) || closes(end)) {
                end = self.with_details(end, limit);
            }
        }
        // Too long for one entry: its lines are taken one by one.
        if end == limit && limit < self.lines.len() {
            from + 1
        } else {
            end
        }
    }

    fn all(&self) -> Vec<Range<usize>> {
        let mut out = Vec::new();
        let mut at = 0;
        while at < self.lines.len() {
            let end = self.end(at);
            out.push(at..end);
            at = end;
        }
        out
    }
}

/// Whether a line says that something went wrong, or where.
fn is_wrong(line: &str, body: &str) -> bool {
    FRAME.is_match(body) || (WRONG.is_match(line) && WRONG.is_match(&without_nothing_wrong(line)))
}

/// How bad it is, in the words of a logger.
const LEVELS: &str =
    "trace|debug|info|notice|warn(?:ing)?|wrn|err(?:or)?|eror|crit(?:ical)?|crt|fatal|ftl|severe|panic|alert|emerg(?:ency)?";

/// What the time a line was written at is called in it.
const NAMES: &str = "time|ts|t|timestamp|datetime|asctime";

/// What can stand in front of that time and says nothing yet: where the line is from
/// (`web-1  | `, `app[7]: `), a level, numbers and signs, what is in brackets, a name
/// with a digit, a dot or a hyphen in it, a month, a day of the week, `name=value`; and
/// in the end what the time is called (`ts=`).
static HEAD: LazyLock<Regex> = LazyLock::new(|| {
    let days = "jan|feb|mar|apr|may|jun|jul|aug|sep|oct|nov|dec|mon|tue|wed|thu|fri|sat|sun";
    let named = r#"\b[\w.-]+(?:\[[^\]]*\]:|\s*\||=(?:"(?:[^"\\]|\\.)*"|[^\s"]*)\s)"#;
    regex(&format!(
        r#"(?i)^(?:\W|\d|_|\[[^\]]*\]|\([^)]*\)|{named}|\b(?:{LEVELS}|{days}|[a-z]|std(?:out|err))\b|\b[a-z_]*\d\w*|\b\w+(?:[.-]\w+)+)*(?:\b(?:{NAMES})="?|\b\w+:)?$"#
    ))
});

static BEHIND_LEVEL: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r"(?i)\b(?:{LEVELS})\b\W*$")));

/// Whether a time behind `front` can be the one of the line by what stands there. Behind
/// `=` it is only when it is called so: `ts=`, not `order.due=` or `user.id=`.
fn is_in_head(front: &str, number: bool) -> bool {
    static CALLED: LazyLock<Regex> = LazyLock::new(|| regex(&format!(r#"(?i)(?:^|[^\w.-])@?(?:{NAMES})="?$"#)));
    let is_value = front.trim_end_matches('"').ends_with('=');
    HEAD.is_match(front) && if is_value { CALLED.is_match(front) } else { !number }
}

/// Whether a time behind `front` is the one of a line in JSON: it has its name, and is
/// not in another object there, but for the one MongoDB puts it in. A `date` can be any,
/// but for the number Fluent Bit begins a line with.
fn is_named(front: &str, number: bool) -> bool {
    static NAMED: LazyLock<Regex> = LazyLock::new(|| {
        regex(&format!(
            r#"(?i)"(?:@?(?:{NAMES})|logged_?at)"\s*:\s*(\{{\s*"\$date"\s*:\s*)?"?$"#
        ))
    });
    static NUMBER: LazyLock<Regex> = LazyLock::new(|| regex(r#"^\W*\{\s*"date"\s*:\s*$"#));
    let near = &front[front.floor_char_boundary(front.len().saturating_sub(40))..];
    match NAMED.captures(near) {
        Some(named) => depth(front) == 1 + usize::from(named.get(1).is_some()),
        None => number && NUMBER.is_match(front),
    }
}

/// How many objects of a line in JSON are open at the end of `front`. A brace in a text
/// opens none: `"unexpected token } in JSON"`.
fn depth(front: &str) -> usize {
    let (mut depth, mut in_text, mut escaped) = (0usize, false, false);
    for byte in front.bytes() {
        match byte {
            _ if escaped => escaped = false,
            b'\\' => escaped = in_text,
            b'"' => in_text = !in_text,
            b'{' if !in_text => depth += 1,
            b'}' if !in_text => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    depth
}

/// A time with a clock.
struct Moment {
    /// Its place in the line, with the day beside it.
    at: Range<usize>,
    /// The day, where the year is there too: how many came before it.
    day: Option<i64>,
    /// Seconds since that day began.
    second: i64,
    /// Written as a number, which may as well be one of an order: only a name tells.
    number: bool,
}

impl Moment {
    /// The first ones of a line. One that has many is no line of a log.
    fn all(line: &str) -> Vec<Moment> {
        const MOST: usize = 40;
        /// Seconds since 1970, or thousandths of them and less.
        static NUMBER: LazyLock<Regex> = LazyLock::new(|| regex(r"\b1\d{9}(?:\d{3}){0,3}(?:\.\d+)?\b"));
        let mut out: Vec<Moment> = Vec::new();
        // A day whose clock may follow.
        let mut waits: Option<(Range<usize>, Option<i64>)> = None;
        for time in TIME.find_iter(line).take(MOST) {
            let text = time.as_str();
            let number = |from: usize| text.get(from..from + 2).and_then(|n| n.parse::<i64>().ok());
            let year = text.get(..4).and_then(|n| n.parse::<i64>().ok());
            let day = year.and_then(|y| Some(days(y, number(5)?, number(8)?)));
            let clock = if day.is_some() { 11 } else { 0 };
            let before = waits
                .take()
                .filter(|(at, _)| day.is_none() && !line[at.end..time.start()].contains(char::is_alphanumeric));
            let (Some(hour), Some(minute)) = (number(clock), number(clock + 3)) else {
                waits = Some((time.range(), day));
                continue;
            };
            let has_second = text.as_bytes().get(clock + 5) == Some(&b':');
            let second = has_second.then(|| number(clock + 6)).flatten().unwrap_or(0);
            out.push(Moment {
                at: before.as_ref().map_or(time.start(), |(at, _)| at.start)..time.end(),
                day: day.or(before.and_then(|(_, day)| day)),
                second: (hour * 60 + minute) * 60 + second,
                number: false,
            });
        }
        for number in NUMBER.find_iter(line).take(MOST) {
            let apart = |m: &Moment| m.at.end <= number.start() || number.end() <= m.at.start;
            if let (Ok(seconds), true) = (number.as_str()[..10].parse::<i64>(), out.iter().all(apart)) {
                out.push(Moment {
                    at: number.range(),
                    day: Some(days(1970, 1, 1) + seconds / DAY),
                    second: seconds % DAY,
                    number: true,
                });
            }
        }
        out.sort_by_key(|m| m.at.start);
        out
    }

    /// How many seconds it is from the other one, where both days are known.
    fn from(&self, other: &Moment) -> Option<i64> {
        Some((self.day? - other.day?) * DAY + self.second - other.second)
    }

    /// Whether both can say the same moment, with a second or two in between: one of them
    /// may be in another zone. Without its day only the minute and the second tell.
    fn is(&self, other: &Moment) -> bool {
        let near = |seconds: i64, step: i64| (seconds + 2).rem_euclid(step) <= 4;
        match self.from(other) {
            Some(apart) => apart.abs() <= 14 * 3600 + 2 && near(apart, 900),
            None => near(self.second - other.second, 3600),
        }
    }
}

const DAY: i64 = 24 * 3600;

/// Days up to this one, from one long ago.
fn days(year: i64, month: i64, day: i64) -> i64 {
    // The year begins with March: so a leap day is its last one.
    let (year, month) = if month > 2 {
        (year, month - 3)
    } else {
        (year - 1, month + 9)
    };
    365 * year + year / 4 - year / 100 + year / 400 + (153 * month + 2) / 5 + day
}

/// A line without the time it was written at, which can be there twice, from a program
/// and from docker or the system's log. Any other time is one the line speaks of, and so
/// is a day without a clock: `ERROR no rates since 2026-12-20 03:00:00`.
fn without_its_time(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    // The line is in `out` up to `at`, where the last time of its own ends.
    let mut at = 0;
    let mut first: Option<&Moment> = None;
    let moments = Moment::all(line);
    for moment in &moments {
        let front = &line[..moment.at.start];
        let between = &front[at..];
        let same = first.is_some_and(|first| moment.is(first));
        // A name says it, but not of another time than the one in front. A whole day has a
        // clock too, that of midnight.
        let by_name = moment.second != 0 && (same || first.is_none()) && is_named(front, moment.number);
        let in_head = |text: &str| is_in_head(text, moment.number);
        let behind = |text: &str| in_head(text) || (BEHIND_LEVEL.is_match(text) && !moment.number);
        let behind_tag = || between.split_once("]: ").is_some_and(|(_, text)| behind(text));
        let is_own = by_name
            || match first {
                None => in_head(between),
                // The very same moment says nothing new, wherever it stands.
                Some(first) if moment.from(first).is_some_and(|apart| apart.abs() <= 2) => true,
                Some(_) => same && (behind(between) || behind_tag()),
            };
        if is_own {
            out.push_str(between);
            out.push('\u{1}');
            at = moment.at.end;
            first = first.or(Some(moment));
        }
    }
    out.push_str(&line[at..]);
    out
}

/// An entry without its times and numbers, and the numbers. In an entry where
/// something went wrong they all stay, but for the time each line begins with:
/// another number is another error, and so is another time in its words.
fn masked(lines: &[&str], read: &[Line]) -> (String, Vec<u64>) {
    let wrong = lines.iter().zip(read).any(|(line, r)| is_wrong(line, r.body));
    let mut out = String::from(if wrong { "\u{3}" } else { "" });
    let mut numbers = Vec::new();
    for line in lines {
        if wrong {
            out.push_str(&without_its_time(line));
        } else {
            let timeless = TIME.replace_all(line, "\u{1}");
            let mut at = 0;
            for number in VARIES.find_iter(&timeless) {
                out.push_str(&timeless[at..number.start()]);
                out.push('\u{2}');
                at = number.end();
                let mut hasher = DefaultHasher::new();
                number.as_str().hash(&mut hasher);
                numbers.push(hasher.finish());
            }
            out.push_str(&timeless[at..]);
        }
        out.push('\n');
    }
    (out, numbers)
}

/// The lines without the entries that repeat others with another time or number,
/// and how many lines were left out. Of more than [`ALIKE`] entries alike the
/// first two and the last stay, and the last says how many came before it.
fn fold(lines: &[&str]) -> (String, usize) {
    let read = Entries {
        lines: lines.iter().map(|l| Line::read(l)).collect(),
    };
    let entries = read.all();
    // What is the same without its numbers, and the values each number has there.
    let mut kinds: HashMap<String, usize> = HashMap::new();
    let mut of_kind: Vec<(usize, Vec<HashSet<u64>>)> = Vec::new();
    let mut found: Vec<Option<(usize, Vec<u64>)>> = Vec::with_capacity(entries.len());
    for entry in &entries {
        if read.lines[entry.start].is_blank() {
            found.push(None);
            continue;
        }
        let (key, numbers) = masked(&lines[entry.clone()], &read.lines[entry.clone()]);
        let kind = *kinds.entry(key).or_insert(of_kind.len());
        if kind == of_kind.len() {
            of_kind.push((0, vec![HashSet::new(); numbers.len()]));
        }
        let (entries_of_it, values) = &mut of_kind[kind];
        *entries_of_it += 1;
        for (seen, number) in values.iter_mut().zip(&numbers) {
            if seen.len() <= FEW {
                seen.insert(*number);
            }
        }
        found.push(Some((kind, numbers)));
    }
    let varies = |kind: usize, place: usize| {
        let (all, values) = &of_kind[kind];
        let different = values[place].len();
        different > FEW || different * 5 >= all * 4
    };
    let mut alike: HashMap<(usize, Vec<u64>), usize> = HashMap::new();
    let mut members: Vec<Vec<usize>> = Vec::new();
    let mut group_of: Vec<Option<usize>> = Vec::with_capacity(entries.len());
    for (e, entry) in found.into_iter().enumerate() {
        let Some((kind, mut numbers)) = entry else {
            group_of.push(None);
            continue;
        };
        for (place, number) in numbers.iter_mut().enumerate() {
            if varies(kind, place) {
                *number = 0;
            }
        }
        let group = *alike.entry((kind, numbers)).or_insert(members.len());
        if group == members.len() {
            members.push(Vec::new());
        }
        members[group].push(e);
        group_of.push(Some(group));
    }
    let mut out = String::new();
    let mut left_out = 0;
    let mut gone = false;
    for (e, entry) in entries.iter().enumerate() {
        let all = group_of[e].map(|g| &members[g]);
        let folded = all.filter(|all| all.len() > ALIKE);
        let last = folded.is_some_and(|all| all.last() == Some(&e));
        // A blank line goes with the entry before it.
        gone = all.map_or(gone, |_| folded.is_some_and(|all| all[0] != e && all[1] != e && !last));
        if gone {
            left_out += entry.len();
            continue;
        }
        for (k, line) in lines[entry.clone()].iter().enumerate() {
            out.push_str(line);
            if let (0, true, Some(all)) = (k, last, folded) {
                out.push_str(&format!(" [+{} alike before]", all.len() - SHOWN));
            }
            out.push('\n');
        }
    }
    (out, left_out)
}

fn said(left_out: usize) -> String {
    format!("{left_out} lines that repeat others with another time or number left out")
}

/// A log with the entries that differ only in their time and numbers shown
/// twice at the start and once at the end of each kind, with how many there
/// were. A number that has only a few values, such as a status, makes another
/// kind; of entries that say something went wrong only equal ones are alike.
pub fn similar(text: &str) -> Option<Short> {
    let lines: Vec<&str> = text.lines().collect();
    let (out, left_out) = fold(&lines);
    (left_out > 0).then(|| Short::new(out, said(left_out)))
}

/// A job and one of its steps, and the lines it printed.
type Step<'a> = (Option<(&'a str, &'a str)>, Vec<&'a str>);

/// `gh run view --log`: each job and step once, then its lines without their
/// time, and lines alike counted. Each step for itself: that a line was there in
/// another job says nothing about this one.
pub fn run_log(text: &str) -> Option<Short> {
    static STAMP: LazyLock<Regex> = LazyLock::new(|| regex(r"^\u{feff}?\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}\.\d+Z ?"));
    let mut steps: Vec<Step> = vec![(None, Vec::new())];
    let (mut read, mut all) = (0, 0);
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        all += 1;
        let mut cells = line.splitn(3, '\t');
        let said = match (cells.next(), cells.next(), cells.next()) {
            (Some(job), Some(name), Some(said)) => {
                read += 1;
                if steps.last().is_none_or(|(step, _)| *step != Some((job, name))) {
                    steps.push((Some((job, name)), Vec::new()));
                }
                let said = STAMP.find(said).map_or(said, |m| &said[m.end()..]).trim_end();
                said.strip_prefix("##[group]").unwrap_or(said)
            }
            _ => line,
        };
        if let Some((_, lines)) = steps.last_mut().filter(|_| !said.is_empty() && said != "##[endgroup]") {
            lines.push(said);
        }
    }
    // Most lines have a job and a step, or it is another output.
    if read == 0 || read * 10 < all * 9 {
        return None;
    }
    let mut out = String::new();
    let mut left_out = 0;
    for (step, lines) in &steps {
        if let Some((job, name)) = step {
            out.push_str(&format!("== {job} / {name}\n"));
        }
        let (text, gone) = fold(lines);
        out.push_str(&text);
        left_out += gone;
    }
    let once = "job and step named once, without the times";
    let what = match left_out {
        0 => once.to_string(),
        n => format!("{once}; {}", said(n)),
    };
    Some(Short::new(out, what))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_alike_are_shown_three_times_and_counted() {
        let mut text = String::from("server started on port 8080\n");
        for n in 0..50 {
            text.push_str(&format!(
                "2026-12-21T10:00:{:02}.123Z GET /orders/{n} 200 {}ms\n",
                n % 60,
                n * 3
            ));
        }
        text.push_str("2026-12-21T10:01:00.000Z shutting down\n");
        let short = similar(&text).unwrap();
        assert_eq!(
            short.text,
            "server started on port 8080\n2026-12-21T10:00:00.123Z GET /orders/0 200 0ms\n2026-12-21T10:00:01.123Z GET /orders/1 200 3ms\n2026-12-21T10:00:49.123Z GET /orders/49 200 147ms [+47 alike before]\n2026-12-21T10:01:00.000Z shutting down\n"
        );
        assert_eq!(
            short.what,
            "47 lines that repeat others with another time or number left out"
        );
    }

    #[test]
    fn a_status_an_exit_code_and_a_count_of_few_are_not_like_others() {
        let mut text = String::new();
        for n in 0..90 {
            let status = match n {
                31 => 500,
                64 => 502,
                _ => 200,
            };
            text.push_str(&format!(
                "INFO 10.0.0.{} \"GET /orders/{n}\" {status} {}ms\n",
                n % 40,
                n * 7
            ));
            let code = if n == 50 { 137 } else { 0 };
            text.push_str(&format!("worker {n} ended with exit code {code}\n"));
            text.push_str(&format!("{}/3 replicas ready\n", if n < 2 { n } else { 3 }));
        }
        let short = similar(&text).unwrap();
        for line in [
            "\"GET /orders/31\" 500 217ms\n",
            "\"GET /orders/64\" 502 448ms\n",
            "worker 50 ended with exit code 137\n",
            "0/3 replicas ready\n",
            "1/3 replicas ready\n",
            "3/3 replicas ready [+85 alike before]\n",
        ] {
            assert!(short.text.contains(line), "{line}: {}", short.text);
        }
        assert!(short.text.lines().count() < 20, "{}", short.text);
    }

    #[test]
    fn errors_with_other_numbers_all_stay() {
        let mut text = String::new();
        for n in 0..20 {
            text.push_str(&format!(
                "10:00:{n:02} request {n} ok\n10:00:{n:02} ERROR order {n} failed\n"
            ));
        }
        let short = similar(&text).unwrap();
        for n in 0..20 {
            assert!(
                short.text.contains(&format!("ERROR order {n} failed\n")),
                "{n}: {}",
                short.text
            );
        }
        assert!(!short.text.contains("request 10 ok"));
        // The same error again and again is one error.
        let same: String = (0..20)
            .map(|n| format!("10:00:{n:02} ERROR connection refused\n"))
            .collect();
        assert_eq!(similar(&same).unwrap().text.lines().count(), 3);
        // A field that says there was none is no error.
        let fine: String = (0..40)
            .map(|n| format!("{{\"id\":{n},\"msg\":\"done\",\"error\":null,\"failed\":0}}\n"))
            .collect();
        assert_eq!(similar(&fine).unwrap().text.lines().count(), 3);
    }

    /// How many of `lines` are shown among 60 ordinary ones.
    fn shown(lines: &[String]) -> usize {
        let mut text: String = (0..60)
            .map(|n| format!("2026-12-21T10:00:{n:02}Z GET /orders/{n} {}ms\n", n * 7))
            .collect();
        for line in lines {
            text.push_str(line);
            text.push('\n');
        }
        let short = similar(&text).expect("the ordinary ones repeat");
        lines.iter().filter(|l| short.text.contains(l.as_str())).count()
    }

    #[test]
    fn every_way_to_write_that_something_went_wrong_is_read() {
        for level in [
            "[10:00:{n} WRN] retry of order {n}",
            "10:00AM ERR no route to order {n}",
            "[10:00:{n} FTL] stopped at order {n}",
            "W1221 10:00:{n}.123456       1 reflector.go:227] watch of order {n} ended",
            "Dec 21 10:00:{n} SEVERE order {n} is lost",
            "10:00:{n} [CRT] order {n} is lost",
            "10:00:{n} ALERT order {n} is lost",
            "10:00:{n} [E] order {n} is lost",
            "[E 261221 10:00:{n} web:12] order {n} is lost",
            "ts=2026-12-21T10:00:{n}Z level=err msg=\"order {n} is lost\"",
            "ts=2026-12-21T10:00:{n}Z lvl=eror msg=\"order {n} is lost\"",
            "ts=2026-12-21T10:00:{n}Z msg=\"order {n} came back\" err=EOF",
            "{\"level\":\"err\",\"order\":{n}}",
            // The value goes on in words.
            "ERROR: 0 of {n} replicas are ready",
            "Error: none of the {n} workers answered",
            "ERROR:  null value in column \"id{n}\" violates a rule",
            // The next one is not zero.
            "10:00:{n} run ended errors=0 failed={n}",
            "10:00:{n} Errors: 0, Failures: {n}",
            "2026/12/21 10:00:{n} handled order {n} in 7ms err=no stock left",
            "10:00:{n} error none of the {n} workers answered",
            "10:00:{n} step {n} err=0.05",
        ] {
            let lines: Vec<String> = (10..40).map(|n| level.replace("{n}", &n.to_string())).collect();
            assert_eq!(shown(&lines), 30, "{level}");
        }
        for nothing in [
            "10:00:{n} run {n} ended errors=0 failed=0",
            "10:00:{n} run {n} Errors: 0 Warnings: 0",
            "{\"time\":\"10:00:{n}\",\"id\":{n},\"error\":null,\"ok\":true}",
            "{\"time\":\"10:00:{n}\",\"id\":{n},\"error\": null }",
            "10:00:{n} batch {n}: 0 errors",
            "ts=2026-12-21T10:00:{n}Z msg=\"order {n} is booked\" err=nil",
            "{\"level\":\"info\",\"order\":{n},\"err\":\"\"}",
            "2026/12/21 10:00:{n} handled order {n} in 7ms err=<nil>",
            "time=2026-12-21T10:00:{n}Z level=INFO msg=\"order {n} is booked\" err=\"<nil>\" attempt=1",
            "10:00:{n} order {n} is booked { err: undefined }",
            "10:00:{n} order {n} is booked, err None",
            "{\"id\":{n},\"msg\":\"booked\",\"err\":{},\"errors\":[]}",
            "10:00:{n} step {n} err=0.00",
            "10:00:{n} batch {n}: 20 ok, 0 err",
        ] {
            let lines: Vec<String> = (10..40).map(|n| nothing.replace("{n}", &n.to_string())).collect();
            assert_eq!(shown(&lines), 3, "{nothing}");
        }
    }

    #[test]
    fn a_time_in_the_words_of_an_error_is_what_it_is_about() {
        let lines: Vec<String> = (10..40)
            .map(|n| format!("Dec 21 10:00:{n} ERROR no backup since 2026-11-{}", n % 30 + 1))
            .collect();
        assert_eq!(shown(&lines), 30);
        for line in [
            "FAILED tests/test_days.py::test_day[2026-11-{n}] - KeyError",
            "ERROR no rates for 2026-11-{n}",
            "ERROR 2026-11-{n} has no rates",
            "2026-11-{n}: no rates, failed",
            "level=error msg=\"no rates for 2026-11-{n}\"",
            "{\"level\":\"error\",\"msg\":\"no rates\",\"day\":\"2026-11-{n}\"}",
            "ERROR the run of 09:00:{n} was killed",
            "10:00:00 ERROR the run of 09:00:{n} was killed",
            // A job that runs every night at the same time, or every hour.
            "2026-12-21T03:00:00Z ERROR no rates for the day from 20{n}-12-20T03:00:00Z",
            "2026-12-21 10:00:01 ERROR order not booked, delivery time: 20{n}-12-24 08:00:00",
            "2026-12-21 10:00:01 ERROR order not booked, slot=20{n}-12-24 08:00:00",
            "{\"level\":\"error\",\"time\":\"2026-12-21T10:00:01Z\",\"slot\":{\"time\":\"08:{n}:00\"}}",
            "{\"level\":\"error\",\"slot\":{\"time\":\"08:{n}:00\"},\"time\":\"2026-12-21T10:00:01Z\"}",
            "{\"level\":\"error\",\"msg\":\"no rates\",\"date\":\"20{n}-12-21T00:00:00Z\"}",
            "{\"level\":\"error\",\"msg\":\"no rates\",\"date\":\"20{n}-12-21T23:00:00Z\"}",
            "2026-12-21T10:01:13.123Z error: no rates {\"date\":\"20{n}-11-08T23:00:00.000Z\"}",
            "2026-12-21T10:01:13.123Z error: no rates {\"time\":\"20{n}-11-08T23:00:00.000Z\"}",
            "2026-12-21T10:01:13.123Z error: no rates {\"day\":{\"$date\":\"20{n}-11-08T23:00:00.000Z\"}}",
            "2026-12-21T10:01:13.123Z ERROR event is lost {\"eventTime\":\"20{n}-11-08T14:30:00Z\"}",
            "error: no rates {\"day\":{\"$date\":\"20{n}-11-08T23:00:00.000Z\"}}",
            "level=error order.due=20{n}-12-24T08:00:00Z msg=\"not booked\"",
            "level=error msg=\"no such user\" user.id=17663112{n}",
            "ERROR [order.id=17663112{n}] not found",
            "level=error chat-id=17663112{n}123 msg=\"no such chat\"",
            "ERROR invalid datetime=2026-12-21T10:{n}:00",
            "Error: time \"08:{n}:61\" is not valid",
            "ERROR 08:00:00-08:{n}:00 is taken",
            "2026-12-21 10:00:01 ERROR order 17663112{n} failed",
            "ERROR: 17663112{n}: no such order",
            "17663112{n} failed",
        ] {
            let lines: Vec<String> = (10..40).map(|n| line.replace("{n}", &n.to_string())).collect();
            assert_eq!(shown(&lines), 30, "{line}");
        }
        // Only the time it was written at differs: the same error, whether written once or twice.
        for line in [
            "Dec 21 10:00:{n} host app[7]: ERROR connection refused",
            "web-1  | 2026-12-21T10:00:{n}.123Z 2026-12-21 10:00:{n},100 ERROR connection refused",
            "E1221 10:00:{n}.123456 7 dial.go:5] connection refused",
            "ERROR 2026-12-21 10:00:{n} connection refused",
            "[ERROR] [2026-12-21 10:00:{n},100] connection refused",
            "[Mon Dec 21 10:00:{n}.123456 2026] [core:error] connection refused",
            "time=\"2026-12-21T10:00:{n}Z\" level=error msg=\"connection refused\"",
            "level=error ts=2026-12-21T10:00:{n}Z msg=\"connection refused\"",
            "{\"level\":\"error\",\"ts\":\"2026-12-21T10:00:{n}.5Z\",\"msg\":\"connection refused\"}",
            "{\"msg\": \"connection refused, an error\", \"@timestamp\": \"2026-12-21T10:00:{n}.5Z\"}",
            "Dec 21 10:00:{n} node-1 kubelet[812]: E1221 10:00:{n}.007919 812 dial.go:5] connection refused",
            "Dec 21 10:00:{n} node-1 dockerd[812]: time=\"2026-12-21T01:00:{n}.5Z\" level=error msg=\"refused\"",
            "2026-12-21T01:00:{n}.5Z {\"level\":\"error\",\"ts\":\"2026-12-21T10:00:{n}Z\",\"msg\":\"refused\"}",
            "2026-12-21T01:00:{n}.5Z app 1 ERROR 2026-12-21 10:00:{n} connection refused",
            "2026-12-21T01:00:{n}.5Z stderr F 2026-12-21 10:00:{n} ERROR connection refused",
            "2026-12-21T10:00:{n}.5Z worker 2026-12-21 10:00:{n},700 ERROR connection refused",
            "2026-12-21T01:00:{n}.5Z app[web.1]: 10:00:{n} ERROR connection refused",
            "E, [2026-12-21T10:00:{n}.000123 #7] ERROR -- : connection refused",
            "71:M 21 Dec 2026 10:00:{n}.000 # Error: connection refused",
            "[Nest] 41  - 12/21/2026, 10:00:{n} AM   ERROR [Db] connection refused",
            "ERROR [main] 2026-12-21 10:00:{n},000 c.s.orders.Db - connection refused",
            "ERROR:app:2026-12-21 10:00:{n},000:connection refused",
            "0|api      | 2026-12-21T10:00:{n}: Error: connection refused",
            "10.0.0.1 - - [21/Dec/2026:10:00:{n} +0000] \"GET /x HTTP/1.1\" 500 12 \"-\" \"error\"",
            "caller=db.go:12 msg=\"connection refused\" ts=2026-12-21T10:00:{n}Z level=error",
            "{\"date\":17663112{n}.123,\"log\":\"error: connection refused\"}",
            "{\"level\":\"error\",\"msg\":\"unexpected token } in JSON\",\"time\":\"2026-12-21T10:00:{n}.5Z\"}",
            "{\"level\":\"error\",\"msg\":\"no \\\" or { here\",\"time\":\"2026-12-21T10:00:{n}.5Z\"}",
            "{\"t\":{\"$date\":\"2026-12-21T10:00:{n}.5+00:00\"},\"s\":\"E\",\"msg\":\"connection refused\"}",
            "error: connection refused {\"timestamp\":\"2026-12-21 10:00:{n}\"}",
            "{\"level\":50,\"time\":17663112{n}123,\"pid\":7,\"msg\":\"error: connection refused\"}",
            "{\"level\":\"error\",\"ts\":17663112{n}.123,\"msg\":\"connection refused\"}",
            "{\"time\":17663112{n}123,\"timestamp\":\"2025-12-21T10:00:{n}.123Z\",\"msg\":\"error: refused\"}",
            "level=error ts=17663112{n}.123 msg=\"connection refused\"",
        ] {
            let lines: Vec<String> = (10..40).map(|n| line.replace("{n}", &n.to_string())).collect();
            assert_eq!(shown(&lines), 3, "{line}");
        }
    }

    #[test]
    fn the_same_moment_is_known_in_another_zone_and_another_way_to_write_it() {
        let same = |line: &str| {
            let all = Moment::all(line);
            assert_eq!(all.len(), 2, "{line}");
            assert_eq!(all[0].is(&all[1]), all[1].is(&all[0]), "{line}");
            all[0].is(&all[1])
        };
        for line in [
            "2026-12-21T10:00:05.123Z 2026-12-21 10:00:05,120",
            "2026-12-21T23:59:59.999Z 2026-12-22 00:00:00",
            "2026-12-31T20:00:05Z 2027-01-01 05:00:05",
            "2026-12-21T10:00:05Z 2026-12-21 15:30:06",
            "2026-02-28T20:00:05Z 2026-03-01 05:00:05",
            "2028-02-29T20:00:05Z 2028-03-01 05:00:05",
            "Dec 21 10:00:05 and 2026-12-21 19:00:06",
            "Dec 21 10:00:05 and 10:00:04",
            "2026-12-21T10:00:05Z and 1797847205123",
        ] {
            assert!(same(line), "{line}");
        }
        for line in [
            "2026-12-21T03:00:00Z and 2026-12-20T03:00:00Z",
            "2028-02-28T20:00:05Z and 2028-03-01 05:00:05",
            "2026-12-21T10:00:05Z and 2026-12-21T10:00:15Z",
            "2026-12-21T10:00:05Z and 08:30:05",
            "10:00:05 and 10:01:05",
        ] {
            assert!(!same(line), "{line}");
        }
        // A day and its clock are one, a day alone is none.
        let all = Moment::all("2026/12/21 - 10:00:05 | no rates for 2026-12-20 | Dec 19");
        assert_eq!((all.len(), all[0].at.clone()), (1, 0..21));
    }

    #[test]
    fn equal_lines_are_counted_as_what_they_are() {
        let text = format!("start\n{}middle\n{}end\n", "tick\n".repeat(5000), "tick\n".repeat(4));
        let short = similar(&text).unwrap();
        assert_eq!(
            short.text,
            "start\ntick\ntick\nmiddle\ntick [+5001 alike before]\nend\n"
        );
        assert!(short.what.starts_with("5001 lines "), "{}", short.what);
        // Few of a kind stay all.
        assert_eq!(similar(&"job 1 done\n".repeat(7)), None);
    }

    fn traceback(line: usize, error: &str) -> String {
        format!(
            "ERROR request failed\nTraceback (most recent call last):\n  File \"/app/orders.py\", line {line}, in create\n    save(order)\n  File \"/app/db.py\", line 31, in save\n    cursor.execute(q)\n{error}\n"
        )
    }

    #[test]
    fn a_traceback_is_shown_or_left_out_as_a_whole() {
        let (one, two) = (
            traceback(57, "psycopg2.errors.UniqueViolation: duplicate key"),
            traceback(112, "psycopg2.OperationalError: server closed the connection"),
        );
        let text = one.repeat(9) + &two + &one;
        let short = similar(&text).unwrap();
        assert!(short.text.contains(&two), "{}", short.text);
        assert_eq!(short.text.matches("line 57, in create").count(), 3, "{}", short.text);
        assert_eq!(short.text.matches("line 31, in save").count(), 4, "{}", short.text);
        assert!(
            short
                .text
                .contains("ERROR request failed [+7 alike before]\nTraceback "),
            "{}",
            short.text
        );
        // With the container and the time docker writes in front.
        let named: String = (0..12)
            .flat_map(|n| {
                one.lines()
                    .map(move |l| format!("web-1  | 2026-12-21T10:00:{n:02}.123456789Z {l}\n"))
                    .collect::<Vec<_>>()
            })
            .collect();
        let short = similar(&named).unwrap();
        assert_eq!(short.text.lines().count(), 3 * 7, "{}", short.text);
        assert!(short.what.starts_with("63 lines "), "{}", short.what);
    }

    #[test]
    fn what_a_program_prints_when_it_crashes_is_one_entry() {
        let ends = |text: &str| {
            let lines: Vec<&str> = text.lines().collect();
            let read = Entries {
                lines: lines.iter().map(|l| Line::read(l)).collect(),
            };
            read.all().iter().map(|r| r.len()).collect::<Vec<_>>()
        };
        for (text, want) in [
            ("a\nError: boom\n    at f (x.js:3:5)\n    at g (x.js:9:1)\nb\n", vec![1, 3, 1]),
            ("java.lang.X: a\n\tat a.B(B.java:1)\nCaused by: java.lang.Y: b\n\tat a.C(C.java:2)\n\t... 12 more\nb\n", vec![5, 1]),
            ("panic: x\n\ngoroutine 1 [running]:\nmain.f()\n\t/a/main.go:12 +0x1d\n\ngoroutine 7 [select]:\nmain.g()\n\t/a/main.go:20\n\nb\n", vec![9, 1, 1]),
            ("thread 'main' panicked at src/main.rs:3:5:\ncalled unwrap on None\nnote: run with `RUST_BACKTRACE=1`\nb\n", vec![3, 1]),
            ("Traceback (most recent call last):\n  File \"a.py\", line 1, in f\nKeyError: 1\n\nDuring handling of the above exception, another exception occurred:\n\nTraceback (most recent call last):\n  File \"a.py\", line 3, in f\nValueError: 2\nb\n", vec![9, 1]),
            ("{\n  \"a\": 1,\n  \"b\": 2\n}\n{\n  \"a\": 3\n}\n", vec![4, 3]),
            // A logger that lines its levels up.
            ("10:00:00     INFO a\n10:00:00 WARNING b\n10:00:00     INFO c\n", vec![1, 1, 1]),
            // Another container in between.
            ("web-1  | Traceback (most recent call last):\ndb-1   |   checkpoint\nweb-1  |   File \"a.py\", line 1, in f\n", vec![2, 1]),
        ] {
            assert_eq!(ends(text), want, "{text}");
        }
    }

    #[test]
    fn a_log_without_repeats_stays() {
        assert_eq!(similar("a\nb\nc\n"), None);
        assert_eq!(similar(""), None);
    }

    #[test]
    fn a_run_log_names_each_step_once() {
        let mut text = String::new();
        for n in 0..5 {
            text.push_str(&format!(
                "test\tRun tests\t2026-12-21T10:00:0{n}.1234567Z line {}\n",
                ["a", "b", "c", "d", "e"][n]
            ));
        }
        text.push_str("test\tRun tests\t2026-12-21T10:00:06.1234567Z ##[group]Set up\ntest\tRun tests\t2026-12-21T10:00:06.1234567Z ##[endgroup]\n");
        text.push_str("lint\tClippy\t2026-12-21T10:00:07.1234567Z ##[error]Process completed with exit code 101.\n");
        let short = run_log(&text).unwrap();
        assert_eq!(
            short.text,
            "== test / Run tests\nline a\nline b\nline c\nline d\nline e\nSet up\n== lint / Clippy\n##[error]Process completed with exit code 101.\n"
        );
        assert_eq!(run_log("plain\ntext\n"), None);
    }

    #[test]
    fn every_job_of_a_matrix_keeps_its_own_lines() {
        let mut text = String::new();
        for node in [18, 20, 22, 24] {
            for n in 0..30 {
                text.push_str(&format!(
                    "build (node {node})\tRun tests\t2026-12-21T10:00:{n:02}.1234567Z ok {n} - case\n"
                ));
            }
            let last = if node == 22 {
                "##[error]Process completed with exit code 1."
            } else {
                "all fine"
            };
            text.push_str(&format!(
                "build (node {node})\tRun tests\t2026-12-21T10:01:00.1234567Z {last}\n"
            ));
        }
        let short = run_log(&text).unwrap();
        for node in [18, 20, 22, 24] {
            let of_job = format!(
                "== build (node {node}) / Run tests\nok 0 - case\nok 1 - case\nok 29 - case [+27 alike before]\n"
            );
            assert!(short.text.contains(&of_job), "{}", short.text);
        }
        let at = short.text.find("##[error]").unwrap();
        assert!(short.text[..at].rfind("node 22").unwrap() > short.text[..at].rfind("node 20").unwrap());
        assert!(
            short
                .what
                .ends_with("; 108 lines that repeat others with another time or number left out"),
            "{}",
            short.what
        );
    }
}
