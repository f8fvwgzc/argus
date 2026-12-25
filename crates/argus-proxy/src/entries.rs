//! What a program prints, read as entries: a line with the ones that belong below
//! it, and all of what a program prints when it crashes. And whether a line says
//! that something went wrong.
//!
//! `argus wrap` counts the entries of a log that are alike with it; the rule for
//! long outputs ([`crate::long`]) finds those that must not be left out. What that
//! rule shows of an output has to stay the same in every version: when a change here
//! makes its test `what_is_shown_is_the_same_in_every_version` fail, it needs a
//! reader of its own.

use regex::Regex;
use std::ops::Range;
use std::sync::LazyLock;

fn regex(pattern: &str) -> Regex {
    Regex::new(pattern).expect("the pattern is a valid regex")
}

/// A time at the start of a line or in it.
const TIMES: &str = r"\d{4}[-/]\d{2}[-/]\d{2}(?:[T ]\d{2}:\d{2}(?::\d{2}(?:[.,]\d+)?)?(?:Z|[+-]\d{2}:?\d{2})?)?|\b\d{2}:\d{2}:\d{2}(?:[.,]\d+)?|\b(?:Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) +\d{1,2}\b";

/// See [`TIMES`].
pub static TIME: LazyLock<Regex> = LazyLock::new(|| regex(TIMES));

/// Names and amounts that change from one line to the next: a UUID, a long hex
/// number, any other number.
pub static VARIES: LazyLock<Regex> = LazyLock::new(|| {
    regex(r"[0-9a-fA-F]{8}(?:-[0-9a-fA-F]{4}){3}-[0-9a-fA-F]{12}|\b(?:0x)?[0-9a-f]*\d[0-9a-f]{7,}\b|\d+(?:\.\d+)?")
});

/// What docker compose and kubectl write in front of a line to say where it is
/// from, or `gh run view --log` (the job and the step), and a time after that.
static START: LazyLock<Regex> = LazyLock::new(|| {
    let of_a_job = r"[^\t]{1,100}\t[^\t]{1,100}\t\u{feff}?";
    regex(&format!(
        r"^(?:({of_a_job})((?:{TIMES}) ?)|([\w.-]+\s+\| ?|\[pod/\S+\] )?((?:{TIMES}) ?)?)"
    ))
});

/// A time of day where a line begins to say something: `Dec 24 10:02:03 web1 ...`.
static CLOCK: LazyLock<Regex> = LazyLock::new(|| regex(r"^\d{2}:\d{2}:\d{2}"));

/// A line that says something went wrong. But for `err`, a level in a few letters
/// counts only in capitals (`[12:00:00 WRN]`, `[E]`), as does the `W1221` klog starts
/// a warning with. The JSON logs of Node have a number for it: `"level":50`.
static WRONG: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r#"(?i)error|\b(?:err|eror)\b|warn|fail|exception|panic|fatal|critical|denied|refused|timed? ?out|traceback|\bE\d{3,}|not ok|cannot|unable|unhealthy|killed|abort|[✖✕✗✘❌]|(?-i:\b(?:WRN|FTL|PNC|CRT|CRIT|SEVERE|ALERT|EMERG)\b|\bW\d{4}\b|\[[CEFW][\] ])|"level":\s?[4-6]0\b"#,
    )
});

/// What looks like that and says that nothing did: `"error":null`, `failed=0`, Go's
/// `err=<nil>`, `no errors`. The first form only when its value ends there, see
/// [`VALUE_ENDS`], `no error` and `no type errors` only when it is all, see [`NO_NAME`].
static NOTHING_WRONG: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r#"(?i)("?\b\w*(?:err|errors?|exceptions?|failed|failures?|warnings?)"?(?:\s*[:=]\s*|\s+)(?:null|nil|none|undefined|"?<nil>"?|false|0(?:\.0+)?|""|\{\}|\[\]))|\b(?:no|without) (?:errors|failures|warnings)(?: or (?:errors|warnings))?\b|\b(?:0|no) (?:errors|failures|failed|warnings)\b|\b(?:0|no|without) (err|error|failure|warning)\b|\b(?:no|without) ([a-z]+) (?:errors|failures|warnings)(?: or (?:errors|warnings))?\b"#,
    )
});

/// What comes after a value: the end of its part, or the next name with a value.
/// `ERROR: 0 of 5 replicas are ready` goes on in words.
static VALUE_ENDS: LazyLock<Regex> = LazyLock::new(|| regex(r#"^(?:\s*(?:[,;|)}\]]|$)|\s+[\w."-]+[=:])"#));

/// What comes after `no error` when it is all. `no error handler` is the name of a thing,
/// and `worker 0 error: peer reset` says what went wrong.
static NO_NAME: LazyLock<Regex> = LazyLock::new(|| {
    regex(
        r"(?i)^(?:\s*(?:[^\s\w:=-]|$)|\s+(?:[-\d]|(?:and|are|at|detected|for|found|in|is|occurred|on|or|reported|so|was|were)\b))",
    )
});

/// A line without what [`NOTHING_WRONG`] finds in it.
fn without_nothing_wrong(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut at = 0;
    for found in NOTHING_WRONG.captures_iter(line) {
        let Some(all) = found.get(0) else { continue };
        let rest = &line[all.end()..];
        let is_amount = || rest.trim_start().starts_with(|c: char| c.is_ascii_digit());
        let ends = match (found.get(1), found.get(2), found.get(3)) {
            (Some(_), ..) => VALUE_ENDS.is_match(rest),
            (_, Some(_), _) => NO_NAME.is_match(rest),
            // `No of errors   12` tells how many.
            (.., Some(_)) => NO_NAME.is_match(rest) && !is_amount(),
            _ => true,
        };
        if ends {
            out.push_str(&line[at..all.start()]);
            at = all.end();
        }
    }
    out.push_str(&line[at..]);
    out
}

/// A line of a stack: `File "x.py", line 3, in f`, `at f (x.js:3:5)`, `x.go:12 +0x1d`.
/// One of a group of exceptions has a bar in front of it.
static FRAME: LazyLock<Regex> = LazyLock::new(|| {
    regex(r#"^\s[\s|]*(?:File "[^"]*", line \d+|at \S|from \S+:\d+:in |\S+\.go:\d+|\.\.\. \d+ |#\d+ \S)"#)
});

/// Lines an entry can have.
const LONGEST: usize = 500;

const TRACEBACK: &str = "Traceback (most recent call last)";

/// How a Go program starts to say that it crashed.
const GO: [&str; 3] = ["panic: ", "fatal error: ", "goroutine "];

/// How a Rust program starts to say so.
fn has_panicked(body: &str) -> bool {
    body.starts_with("thread '") && body.contains(" panicked at ")
}

/// A line read from where it says something.
pub struct Line<'a> {
    /// The container it is from, or the job.
    pub source: &'a str,
    /// It has a time of its own.
    pub timed: bool,
    /// And that is not a date alone: a program wrote it while it ran.
    pub logged: bool,
    pub body: &'a str,
    /// Blanks in front of the body; a tab is as good as four.
    pub indent: usize,
}

impl<'a> Line<'a> {
    fn read(line: &'a str) -> Line<'a> {
        let start = START.captures(line);
        let part = |k: usize| start.as_ref().and_then(|c| c.get(k).or(c.get(k + 2)));
        let (source, time) = (part(1).map_or("", |m| m.as_str()), part(2).map_or("", |m| m.as_str()));
        let body = &line[source.len() + time.len()..];
        let blanks = body.chars().take_while(|c| c.is_whitespace());
        Line {
            source,
            timed: !time.is_empty(),
            logged: time.contains(':') || (!time.is_empty() && CLOCK.is_match(body)),
            body,
            indent: blanks.map(|c| if c == '\t' { 4 } else { 1 }).sum(),
        }
    }

    pub fn is_blank(&self) -> bool {
        self.body.trim().is_empty()
    }
}

/// The lines of an output, read as entries: a line with the indented ones below it,
/// and all of what a program prints when it crashes. What belongs together is
/// shown together or left out together.
pub struct Entries<'a> {
    pub lines: Vec<Line<'a>>,
}

impl<'a> Entries<'a> {
    pub fn read(lines: &[&'a str]) -> Entries<'a> {
        Entries {
            lines: lines.iter().map(|line| Line::read(line)).collect(),
        }
    }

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
        } else if self.starts(from, limit, &GO) {
            // Go: the stacks of its goroutines, each up to a blank line.
            end = self.block(from, limit);
            loop {
                let next = self.after_blank(end, limit);
                if !self.starts(next, limit, &["goroutine "]) {
                    break;
                }
                end = self.block(next, limit);
            }
        } else if has_panicked(first.body) {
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

    /// Whether an entry is what a program prints when it crashes: it says so, or
    /// most of what is below its first line are lines of a stack.
    pub fn is_stack(&self, entry: &Range<usize>) -> bool {
        let lines = &self.lines[entry.clone()];
        let frames = lines.iter().filter(|line| FRAME.is_match(line.body)).count();
        frames * 2 > entry.len()
            || self.starts(entry.start, entry.end, &GO)
            || lines
                .iter()
                .any(|line| line.body.contains(TRACEBACK) || has_panicked(line.body))
    }

    /// The lines of each entry, in order.
    pub fn all(&self) -> Vec<Range<usize>> {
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

/// A test, a step or a program that failed, by the word or the level that stands in
/// its place for that, or by how it ended.
static FAILED: LazyLock<Regex> = LazyLock::new(|| {
    regex(concat!(
        // In front of a test, also behind the name of its package: `web:test: FAIL a.test.ts`.
        r"^\s*(?:[\w@./:#-]+:\s+)?(?:\W*FAIL(?:ED|URES?)?\b|not ok\b|\(fail\)\s|\u{25cf}\s\S|Failed\s\S.*\[[^\]]+\]\s*$|\d+\)\s(?:test\s|\S+::\S))",
        // Behind it: `test a ... FAILED`, `a.py::test_b FAILED [ 12%]`, `| FAIL |`, `***Failed  0.02 sec`.
        r"|(?:\.{2,}|\s)(?:FAILED|FAIL|ERROR)\b[\s|]*(?:(?:in\s+)?[\d.]+\s*m?s(?:ec)?)?\s*(?:\([^)]*\)|\[[^\]]*\])?\s*$",
        r"|\*{3}(?:Failed|Exception|Timeout)\b|' failed \([^)]*\)\.?$|^\S+:\d+: Failure\s*$",
        // Levels.
        r"|^(?:.{0,100}?[\s\[|<(])?(?:ERROR|FATAL|CRITICAL|SEVERE|PANIC|EMERG|ALERT|CRIT|FTL)(?:[\]|>):]|\s+[^\s=(])",
        r#"|\[(?i:error|fatal|critical|crit|alert|emerg)\]|\b(?i:level|lvl|severity)"?\s?[=:]\s?"?(?i:err|fatal|crit|panic|alert|emerg)|"level":\s?[56]0\b"#,
        r"|^\s*(?i:error|fatal|fatal error|failure/error)(?:\[\w+\]|\([\w/@-]+\)|\s[A-Z]{1,4}\d+)?:\s|^(?:npm|yarn|pnpm) (?:error|ERR!)|^E\s{2,}\S",
        r"|^\s*(?:[\w$]+\.)*\w*(?:Error|Exception)(?:\s\[\w+\])?:\s",
        // Of a place: `a.c:3:5: error: ...`, `a.ts(3,5): error ...`, `  3:5  error  ...`.
        r"|^\s*\S+?[:(]\d+(?:[:,]\d+)?\)?:?\s(?:-\s)?(?:fatal |internal )?error\b|^\s+\d+:\d+\s+error\s",
        // How a program ended.
        r"|(?i:\bexit(?:ed|s)?\s(?:with\s)?(?:a\s)?(?:code|status|value)[\s:=]*-?[1-9]|\bnon-?zero (?:exit|status)|\bcode=(?:dumped|killed)\b|\bstatus=[1-9]\d*/)",
        r"|(?i:\bsegmentation fault\b|\bcore dumped\b|\bout of memory\b)|\bSIG(?:SEGV|ABRT|BUS|ILL|FPE|KILL)\b|make(?:\[\d+\])?: \*\*\* ",
    ))
});

/// Whether a line says by its form that something failed: not only that one of its
/// words is one for that.
pub fn has_failed(body: &str) -> bool {
    FAILED.is_match(body) && FAILED.is_match(&without_nothing_wrong(body))
}

/// Whether it is a line of a stack: where the program was, not what happened.
pub fn is_frame(body: &str) -> bool {
    FRAME.is_match(body)
}

/// Whether a line says that something went wrong, or where.
pub fn is_wrong(line: &str, body: &str) -> bool {
    is_frame(body) || (WRONG.is_match(line) && WRONG.is_match(&without_nothing_wrong(line)))
}
