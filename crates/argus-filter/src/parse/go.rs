//! Go: `go test` (text and `-json`), `go build` and `go vet`.
//!
//! In text mode each failing test is a `--- FAIL: name (time)` line, subtests indented
//! under their parent; what the test logged is indented under it, or, with `-v`, was
//! printed before it under `=== RUN name`. Each package ends with `ok pkg`, `FAIL pkg`
//! or `? pkg [no test files]`. Compile and vet errors are `file.go:line:col: message`.
//!
//! A test names its file without a folder, so with several packages each failure also
//! names its package.
//!
//! In JSON mode (`go test -json`) every line is an event; a test's output is collected
//! from its `output` events and reported when its `fail` event comes.

use super::{closing_state, generic, is_global_epilogue, mark, number, pattern, Parsed};
use crate::format::{clip_lines, failure, CUT};
use crate::Failure;
use serde_json::{Map, Value};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;

// Lines that only say a test started, paused, went on, passed or was skipped.
pattern!(PROGRESS, r"^\s*(?:=== (?:RUN|PAUSE|CONT|NAME)\b|--- (?:PASS|SKIP):)");
pattern!(SKIPPED, r"^\s*--- SKIP:");
pattern!(RUN, r"^=== (RUN|PAUSE|CONT|NAME)\s+(\S+)");
pattern!(PASSED, r"^\s*--- (PASS|SKIP): (\S+)");
pattern!(FAILED, r"^(\s*)--- FAIL: (\S+)(?: \(.*\))?\s*$");
// What `t.Errorf` prints: `    cart_test.go:7: Total() = 3.01, want 3`.
pattern!(LOGGED, r"^\s+(\S+\.go):(\d+):\s?(.*)$");
pattern!(LOCATED, r"(\S+\.go):(\d+):\s?(.*)$");
pattern!(PANIC, r"^(panic|fatal error): (.*)$");
pattern!(TIMED_OUT, r"^panic: test timed out after ");
// A test in the list Go prints when the time is over: `		TestHang (1s)`.
pattern!(HANGING, r"^\s+(Test\S+|Fuzz\S+|Example\S*) \(");
pattern!(GOROUTINE, r"^goroutine \d+ (?:gp=\S+ .*)?\[");
// The second line of a stack frame: `	/home/dev/shop/pricing/pricing.go:3 +0x20`.
pattern!(FRAME, r"^\s+(\S.*\.(?:go|s)):\d+(?: \+0x[0-9a-f]+)?$");
pattern!(HEADER, r"^# \[?([^\s\]]+)\]?");
pattern!(BUILD, r"^(vet: )?(\S+\.go):(\d+):(\d+): (.+)$");
// Package lines, in the shape `go test` prints them (a tab-separated time or a
// bracketed reason): jest prints `FAIL src/a.test.ts` too.
pattern!(OK, r"^ok\s+(\S+)\s+(?:\(cached\)|\d+(?:\.\d+)?s\b)");
// A package line that says no more than that: not the one with a coverage.
pattern!(
    PLAIN_OK,
    r"^ok\s+\S+\s+(?:\(cached\)|\d+(?:\.\d+)?s)(?:\s+\[no tests to run\])?\s*$"
);
pattern!(NONE_RAN, r"^ok\s.*\[no tests to run\]\s*$");
pattern!(
    FAIL_PKG,
    r"^FAIL\s+(\S+)\s+(?:\d+(?:\.\d+)?s\b|\[(?:build|setup) failed\]|\(cached\))"
);
pattern!(NO_TESTS, r"^\?\s+(\S+)\s+\[no test files\]");
pattern!(REASON, r"\[([a-z ]+)\]\s*$");
// What `go test` prints after the last package line.
pattern!(EPILOGUE, r"^(?:FAIL|PASS)$");
pattern!(EXIT_STATUS, r"^exit status \d+$");
// Lines that say nothing the summary does not say.
pattern!(
    SAYS_NOTHING,
    r"^(?:FAIL|PASS|exit status \d+|testing: warning: no tests to run|go: (?:downloading|extracting|finding|found) .*)$"
);
/// The line the race detector prints around a report.
const RACE_BAR: &str = "==================";
const RACE: &str = "WARNING: DATA RACE";

/// Longest goroutine trace kept with a panic, in lines, and how many of them.
const GOROUTINE_LINES: usize = 20;
const GOROUTINES: usize = 4;
/// Lines looked through for the first goroutine after a panic: the tests that were
/// running when the time was over are listed in between.
const BEFORE_GOROUTINES: usize = 60;
/// Race reports kept with a failing test, and the lines kept of each.
const RACES: usize = 2;
const RACE_LINES: (usize, usize) = (26, 8);
/// Longest continuation of a compile error kept (`have (int)`, `want (string)`).
const BUILD_DETAIL_LINES: usize = 6;
/// Longest reason kept of a package that failed without a failing test, in bytes.
const REASON_BYTES: usize = 2_000;
/// Lines kept from each end of what stands under a failed example.
const EXAMPLE_LINES: usize = 20;

pub(crate) fn parse(text: &str) -> Parsed {
    let json = text
        .lines()
        .find(|l| l.trim_start().starts_with('{'))
        .and_then(event)
        .is_some();
    if json {
        parse_json(text)
    } else {
        parse_text(text)
    }
}

/// Package counts for the summary.
#[derive(Default)]
struct Packages {
    ok: usize,
    /// How many of them passed without running a test (`-run` matched nothing there).
    none_ran: usize,
    failed: usize,
    without_tests: usize,
}

impl Packages {
    fn summary(&self) -> Option<String> {
        if self.ok + self.failed + self.without_tests == 0 {
            return None;
        }
        let counts = format!(
            "{} packages ok, {} failed, {} without test files",
            self.ok, self.failed, self.without_tests
        );
        Some(match self.none_ran {
            0 => counts,
            n if n == self.ok && self.failed == 0 => format!("no test ran; {counts}"),
            n => format!("{counts}; {n} of the ok packages ran no test"),
        })
    }
}

fn parse_text(text: &str) -> Parsed {
    let lines: Vec<&str> = text.lines().collect();
    let mut read = vec![false; lines.len()];
    mark(&mut read, &lines, &[&SAYS_NOTHING]);
    let mut parsed = Parsed::default();
    let mut packages = Packages::default();
    let mut recognised = false;
    // The lines since the last package line, and the first failure read in them.
    let (mut segment, mut segment_failures) = (0, 0);
    // The failures of each package.
    let mut owners: Vec<(Range<usize>, &str)> = Vec::new();
    // The package a `# pkg` header names, and the packages whose build errors were read.
    let mut building: Option<(usize, &str)> = None;
    let mut broken: BTreeSet<&str> = BTreeSet::new();
    // The test that is running (a panic is its), and the test whose `-v` output the
    // indented lines are.
    let (mut running, mut current): (Option<&str>, Option<&str>) = (None, None);
    let mut output: HashMap<&str, Vec<usize>> = HashMap::new();
    // Race reports not yet given to a failing test.
    let mut races: Vec<Range<usize>> = Vec::new();

    let mut i = 0;
    while i < lines.len() {
        let at = i;
        let line = lines[at];
        i += 1;
        if let Some(c) = RUN.captures(line) {
            read[at] = true;
            let name = c.get(2).map_or("", |m| m.as_str());
            recognised |= &c[1] == "RUN";
            if &c[1] == "PAUSE" {
                current = None;
            } else {
                (running, current) = (Some(name), Some(name));
            }
            continue;
        }
        if let Some(c) = PASSED.captures(line) {
            // A skipped test is not a passed one: its line is shown with its reason.
            read[at] = &c[1] == "PASS";
            recognised |= &c[1] == "PASS";
            if running == c.get(2).map(|m| m.as_str()) {
                running = None;
            }
            current = None;
            continue;
        }
        if let Some(c) = FAILED.captures(line) {
            recognised = true;
            let indent = c[1].len();
            let name = c.get(2).map_or("", |m| m.as_str());
            // What an example printed and should have printed is not indented. A crash after
            // both is another's.
            let example = name.starts_with("Example") && lines.get(i) == Some(&"got:");
            let mut wanted = false;
            let ends = |l: &&str| {
                wanted |= *l == "want:";
                let crash = PANIC.is_match(l) || *l == RACE_BAR;
                PROGRESS.is_match(l) || FAILED.is_match(l) || is_package_line(l) || (wanted && crash)
            };
            let len = if example {
                lines[i..].iter().position(ends).unwrap_or(lines.len() - i)
            } else {
                lines[i..].iter().take_while(|l| indentation(l) > indent).count()
            };
            let end = i + len;
            // What is indented under the line, and what `-v` printed before it when that
            // names no place.
            let mut own: Vec<usize> = (i..end).filter(|&k| !PROGRESS.is_match(lines[k])).collect();
            // What the examples after it logged is not indented either: of many lines those in
            // the middle are left among the ones not read.
            let cut = example && own.len() > 2 * EXAMPLE_LINES;
            if cut {
                own.drain(EXAMPLE_LINES..own.len() - EXAMPLE_LINES);
            }
            if own_location(own.iter().map(|&k| lines[k])).is_none() {
                own.splice(0..0, output.remove(name).unwrap_or_default());
            }
            read[at] = true;
            for &k in &own {
                read[k] = true;
            }
            let mut own: Vec<&str> = own.iter().map(|&k| lines[k]).collect();
            if cut {
                own.insert(own.len() - EXAMPLE_LINES, CUT);
            }
            let raced = race_reports(&lines, &std::mem::take(&mut races));
            parsed.failures.push(test_failure(name, &own, raced));
            if indent == 0 {
                running = Some(name);
            }
            current = None;
            if example {
                i = end;
            }
            // Subtests are failures of their own: the lines under this one are read again.
            continue;
        }
        if let Some(c) = PANIC.captures(line) {
            let (excerpt, end) = crash_report(&lines, at);
            let hanging = hanging_test(&lines[at..end]);
            let name = match hanging.or(running) {
                Some(test) => format!("{} in {test}", &c[1]),
                None => c[1].to_string(),
            };
            read[at..end].fill(true);
            i = end;
            parsed.failures.push(failure("", None, &name, &c[2], &excerpt));
            current = None;
            continue;
        }
        if line == RACE_BAR && lines.get(i) == Some(&RACE) {
            let end = (i..lines.len())
                .find(|&k| lines[k] == RACE_BAR || is_package_line(lines[k]))
                .unwrap_or(lines.len());
            races.push(i..end);
            i = if lines.get(end) == Some(&RACE_BAR) {
                end + 1
            } else {
                end
            };
            read[at..i].fill(true);
            continue;
        }
        if let Some(c) = HEADER.captures(line) {
            building = c.get(1).map(|m| (at, m.as_str()));
            continue;
        }
        if let Some(c) = BUILD.captures(line) {
            let detail = build_detail(&lines, &mut i);
            read[at..i].fill(true);
            parsed.failures.push(build_failure(&c, &detail));
            if let Some((header, package)) = building {
                // `# pkg` and, for vet, `# [pkg]` under it.
                read[header] = true;
                if header > 0 && HEADER.is_match(lines[header - 1]) {
                    read[header - 1] = true;
                }
                broken.insert(package);
            }
            continue;
        }
        let package = if let Some(c) = OK.captures(line) {
            packages.ok += 1;
            packages.none_ran += usize::from(NONE_RAN.is_match(line));
            read[at] = PLAIN_OK.is_match(line);
            c.get(1)
        } else if let Some(c) = FAIL_PKG.captures(line) {
            packages.failed += 1;
            read[at] = true;
            let pkg = c.get(1).map_or("", |m| m.as_str());
            if !races.is_empty() {
                // Not one of a failing test: `TestMain` or what it left running.
                let raced = race_reports(&lines, &std::mem::take(&mut races));
                parsed
                    .failures
                    .push(failure("", None, "data race", "outside of a failing test", &raced));
            }
            if parsed.failures.len() == segment_failures && !broken.contains(pkg) {
                // Nothing said why: the package's own lines are the reason.
                let own: Vec<&str> = (segment..at)
                    .filter(|&k| !lines[k].trim().is_empty() && !PROGRESS.is_match(lines[k]))
                    .filter(|&k| !EPILOGUE.is_match(lines[k]))
                    .inspect(|&k| read[k] = true)
                    .map(|k| lines[k])
                    .collect();
                parsed.failures.push(package_failure(pkg, line, &own));
            }
            c.get(1)
        } else if let Some(c) = NO_TESTS.captures(line) {
            packages.without_tests += 1;
            read[at] = true;
            c.get(1)
        } else {
            None
        };
        if let Some(package) = package {
            recognised = true;
            owners.push((segment_failures..parsed.failures.len(), package.as_str()));
            (segment, segment_failures) = (i, parsed.failures.len());
            (running, current, building) = (None, None, None);
            races.clear();
            output.clear();
            continue;
        }
        if let Some(name) = current.filter(|_| line.starts_with(char::is_whitespace)) {
            output.entry(name).or_default().push(at);
        }
    }
    if owners.len() > 1 {
        for (failures, package) in owners {
            for f in &mut parsed.failures[failures] {
                name_package(f, package);
            }
        }
    }
    parsed.recognised = recognised;
    parsed.summary = packages.summary();
    parsed.read = read;
    (parsed.closed, parsed.trailing) = closing_state(text, &[&OK, &FAIL_PKG, &NO_TESTS], &[&EPILOGUE]);
    parsed
}

/// Adds the package to the name of a failing test: its file has no folder. A compile
/// error names its folder, and `FAIL pkg` its package.
fn name_package(f: &mut Failure, package: &str) {
    if !(f.name == "build" || f.name == "vet" || f.name.starts_with("FAIL ")) {
        f.name = format!("{} ({package})", f.name);
    }
}

/// Leading spaces and tabs.
fn indentation(line: &str) -> usize {
    line.len() - line.trim_start_matches([' ', '\t']).len()
}

/// The bracketed reason of a `FAIL pkg [build failed]` line, or nothing (a time).
fn reason(line: &str) -> &str {
    REASON.captures(line).and_then(|c| c.get(1)).map_or("", |m| m.as_str())
}

/// A package that failed without a failing test or a compile error: what it printed.
fn package_failure(package: &str, fail_line: &str, own: &[&str]) -> Failure {
    let said: Vec<String> = if own.is_empty() {
        Vec::new()
    } else {
        generic::excerpt(&own.join("\n"), REASON_BYTES)
            .lines()
            .map(str::to_string)
            .collect()
    };
    failure("", None, &format!("FAIL {package}"), reason(fail_line), &said)
}

/// One failing test, from its own lines and the race reports printed while it ran.
fn test_failure(name: &str, lines: &[&str], raced: Vec<String>) -> Failure {
    let at = own_location(lines.iter().copied());
    let (file, line, message) = match at.and_then(|at| LOGGED.captures(lines[at])) {
        Some(c) => (
            c.get(1).map_or("", |m| m.as_str()),
            number(&c[2]),
            c.get(3).map_or("", |m| m.as_str()),
        ),
        None => ("", None, ""),
    };
    // `testing.go:1490: race detected during execution of test`: the place is the report's.
    let (file, line) = if file == "testing.go" { ("", None) } else { (file, line) };
    let excerpt: Vec<String> = lines
        .iter()
        .enumerate()
        .filter(|(i, _)| Some(*i) != at)
        .map(|(_, l)| l.to_string())
        .chain(raced)
        .collect();
    failure(file, line, name, message, &excerpt)
}

/// The first logged location of the test itself, before any subtest's `--- FAIL`.
fn own_location<'a>(lines: impl Iterator<Item = &'a str>) -> Option<usize> {
    lines
        .take_while(|l| !FAILED.is_match(l))
        .position(|l| LOGGED.is_match(l))
}

/// The first reports of the race detector, each cut in its middle, and how many more.
fn race_reports(lines: &[&str], races: &[Range<usize>]) -> Vec<String> {
    let mut out = Vec::new();
    for race in races.iter().take(RACES) {
        let report = lines[race.clone()].iter().map(|l| l.to_string()).collect();
        out.extend(clip_lines(report, RACE_LINES.0, RACE_LINES.1));
    }
    if races.len() > RACES {
        out.push(format!("({} more data races)", races.len() - RACES));
    }
    out
}

/// The only test that was running when the time was over.
fn hanging_test<'a>(lines: &[&'a str]) -> Option<&'a str> {
    let mut hanging = lines
        .iter()
        .take_while(|l| !GOROUTINE.is_match(l))
        .filter_map(|l| HANGING.captures(l).and_then(|c| c.get(1)))
        .map(|m| m.as_str());
    let first = hanging.next()?;
    (TIMED_OUT.is_match(lines[0]) && hanging.next().is_none()).then_some(first)
}

/// What follows the `panic:` or `fatal error:` line at `at`: a repeated panic, a signal
/// or the tests that were running, then a trace per goroutine. Kept are the goroutine
/// that panicked and those that were in code outside Go's own library, each cut at
/// [`GOROUTINE_LINES`]: after a time-out the first one is only the clock's. Returns the
/// lines and where reading goes on.
fn crash_report(lines: &[&str], at: usize) -> (Vec<String>, usize) {
    let from = at + 1;
    let ends = |k: usize| is_package_line(lines[k]) || EXIT_STATUS.is_match(lines[k]);
    let header = (from..lines.len())
        .take(BEFORE_GOROUTINES)
        .take_while(|&k| !ends(k))
        .find(|&k| GOROUTINE.is_match(lines[k]));
    let Some(header) = header else {
        return (Vec::new(), from);
    };
    let mut traces: Vec<&[&str]> = Vec::new();
    let mut i = header;
    loop {
        let start = i;
        while i < lines.len() && !lines[i].trim().is_empty() && !ends(i) {
            i += 1;
        }
        traces.push(&lines[start..i]);
        match (i..lines.len()).find(|&k| !lines[k].trim().is_empty()) {
            Some(k) if k > i && GOROUTINE.is_match(lines[k]) => i = k,
            _ => break,
        }
    }

    // Go's library lies where `testing` does.
    let library = lines[header..i]
        .iter()
        .filter_map(|l| FRAME.captures(l).and_then(|c| c.get(1)))
        .find_map(|m| m.as_str().strip_suffix("testing/testing.go"));
    let clock = |trace: &[&str]| trace.iter().any(|l| l.contains(".startAlarm"));
    let timed_out = TIMED_OUT.is_match(lines[at]);
    let mut kept: Vec<&[&str]> = traces
        .iter()
        .enumerate()
        .filter(|(n, t)| (*n == 0 && !timed_out) || (!clock(t) && in_own_code(t, library)))
        .map(|(_, t)| *t)
        .collect();
    if kept.is_empty() {
        kept = traces.iter().copied().filter(|t| !clock(t)).collect();
    }
    if kept.is_empty() {
        kept = traces.clone();
    }
    kept.truncate(GOROUTINES);

    let mut excerpt: Vec<String> = lines[from..header]
        .iter()
        .filter(|l| !l.trim().is_empty())
        .map(|l| l.to_string())
        .collect();
    for trace in &kept {
        let trace = trace.iter().map(|l| l.to_string()).collect();
        excerpt.extend(clip_lines(trace, GOROUTINE_LINES - 1, 0));
    }
    if traces.len() > kept.len() {
        excerpt.push(format!("({} more goroutines)", traces.len() - kept.len()));
    }
    (excerpt, i)
}

/// Whether a goroutine was in code that is not Go's own: a frame in a file outside of
/// `library`, the folder Go's packages lie in. That folder is empty when the paths were
/// trimmed; then a package without a dot in its first part is taken for one of Go's.
fn in_own_code(trace: &[&str], library: Option<&str>) -> bool {
    trace.iter().filter_map(|l| FRAME.captures(l)).any(|c| {
        let path = c.get(1).map_or("", |m| m.as_str());
        match library {
            _ if path == "_testmain.go" => false,
            Some("") => path.split('/').next().is_some_and(|first| first.contains('.')),
            Some(library) => !path.starts_with(library),
            None => true,
        }
    })
}

fn is_package_line(line: &str) -> bool {
    OK.is_match(line) || FAIL_PKG.is_match(line) || NO_TESTS.is_match(line) || EPILOGUE.is_match(line)
}

/// The tab-indented lines under a compile error.
fn build_detail(lines: &[&str], i: &mut usize) -> Vec<String> {
    let mut detail = Vec::new();
    while *i < lines.len() && lines[*i].starts_with('\t') {
        if detail.len() < BUILD_DETAIL_LINES {
            detail.push(lines[*i][1..].to_string());
        }
        *i += 1;
    }
    detail
}

fn build_failure(c: &regex::Captures, detail: &[String]) -> Failure {
    let name = if c.get(1).is_some() { "vet" } else { "build" };
    failure(&c[2], number(&c[3]), name, &c[5], detail)
}

/// A `go test -json` event: an object with an `Action`.
fn event(line: &str) -> Option<Map<String, Value>> {
    match serde_json::from_str::<Value>(line.trim()) {
        Ok(Value::Object(map)) if map.get("Action").is_some_and(Value::is_string) => Some(map),
        _ => None,
    }
}

fn field<'a>(map: &'a Map<String, Value>, key: &str) -> &'a str {
    map.get(key).and_then(Value::as_str).unwrap_or("")
}

fn parse_json(text: &str) -> Parsed {
    let lines: Vec<&str> = text.lines().collect();
    let mut read = vec![false; lines.len()];
    let mut parsed = Parsed {
        recognised: true,
        ..Parsed::default()
    };
    let mut packages = Packages::default();
    // Output per (package, test) in the order they came; the package's own output has an
    // empty test.
    let mut output: Vec<((String, String), Vec<String>)> = Vec::new();
    let mut places: HashMap<(String, String), usize> = HashMap::new();
    let mut failed_tests: Vec<((String, String), Vec<String>)> = Vec::new();
    let mut ended: BTreeSet<(String, String)> = BTreeSet::new();
    // Failed packages, and whether the event says their build failed.
    let mut failed_packages: Vec<(String, bool)> = Vec::new();
    // Build output per import path, in the order the builds reported.
    let mut builds: Vec<(String, Vec<String>)> = Vec::new();
    let mut build_failed: Vec<String> = Vec::new();
    // Lines that are not events: build errors an older `go` printed to stderr.
    let mut plain: Vec<usize> = Vec::new();
    let mut closing: Option<usize> = None;

    for (at, line) in lines.iter().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let Some(e) = event(line) else {
            plain.push(at);
            continue;
        };
        read[at] = true;
        let (package, test) = (field(&e, "Package").to_string(), field(&e, "Test").to_string());
        match field(&e, "Action") {
            "output" => {
                let text = field(&e, "Output");
                let key = (package, test);
                let place = *places.entry(key.clone()).or_insert_with(|| {
                    output.push((key, Vec::new()));
                    output.len() - 1
                });
                let new = text.strip_suffix('\n').unwrap_or(text).split('\n');
                output[place].1.extend(new.map(str::to_string));
            }
            "fail" if !test.is_empty() => {
                // With `-count` a test ends more than once: what it said belongs to this run.
                let key = (package, test);
                let said = places.get(&key).map(|&at| std::mem::take(&mut output[at].1));
                ended.insert(key.clone());
                failed_tests.push((key, said.unwrap_or_default()));
            }
            "pass" | "skip" if !test.is_empty() => {
                ended.insert((package, test));
            }
            "fail" => {
                packages.failed += 1;
                failed_packages.push((package, e.contains_key("FailedBuild")));
                closing = Some(at);
            }
            "pass" => {
                packages.ok += 1;
                closing = Some(at);
            }
            "skip" => {
                packages.without_tests += 1;
                closing = Some(at);
            }
            "build-output" => {
                let import = first_word(field(&e, "ImportPath")).to_string();
                let text = field(&e, "Output");
                let new: Vec<String> = text
                    .strip_suffix('\n')
                    .unwrap_or(text)
                    .split('\n')
                    .map(str::to_string)
                    .collect();
                match builds.iter_mut().find(|(i, _)| *i == import) {
                    Some((_, lines)) => lines.extend(new),
                    None => builds.push((import, new)),
                }
            }
            "build-fail" => build_failed.push(first_word(field(&e, "ImportPath")).to_string()),
            _ => {}
        }
    }
    // A panic or the end of the time stops the program before its test has an end.
    for (key, said) in &output {
        let died = !key.1.is_empty() && !ended.contains(key) && failed_packages.iter().any(|(p, _)| *p == key.0);
        if died && said.iter().any(|l| !l.trim().is_empty() && !PROGRESS.is_match(l)) {
            failed_tests.push((key.clone(), said.clone()));
        }
    }
    packages.none_ran = output
        .iter()
        .filter(|((_, test), said)| test.is_empty() && said.iter().any(|l| NONE_RAN.is_match(l)))
        .count();

    // Compile errors, from build events and from plain lines.
    let mut broken: BTreeSet<String> = BTreeSet::new();
    for (import, lines) in &builds {
        let refs: Vec<&str> = lines.iter().map(String::as_str).collect();
        if read_build_errors(&refs, &mut parsed.failures) > 0 {
            broken.insert(import.clone());
        }
    }
    for import in &build_failed {
        if !broken.contains(import) {
            let lines = builds
                .iter()
                .find(|(i, _)| i == import)
                .map(|(_, l)| l.clone())
                .unwrap_or_default();
            parsed.failures.push(failure("", None, "build", "build failed", &lines));
            broken.insert(import.clone());
        }
    }
    let before = parsed.failures.len();
    let plain_lines: Vec<&str> = plain.iter().map(|&at| lines[at]).collect();
    read_build_errors(&plain_lines, &mut parsed.failures);
    let mut header: Option<usize> = None;
    let mut under_error = false;
    for &at in &plain {
        if let Some(c) = HEADER.captures(lines[at]) {
            header = Some(at);
            under_error = false;
            if broken.contains(&c[1]) {
                read[at] = true;
            }
        } else if BUILD.is_match(lines[at]) {
            read[at] = true;
            under_error = true;
            if let Some(header) = header {
                read[header] = true;
                broken.extend(HEADER.captures(lines[header]).map(|c| c[1].to_string()));
            }
        } else {
            // The indented lines under a compile error are its detail.
            under_error = under_error && lines[at].starts_with('\t');
            read[at] = under_error || SAYS_NOTHING.is_match(lines[at]);
        }
    }
    let build_errors = !broken.is_empty() || parsed.failures.len() > before;

    let several = packages.ok + packages.failed + packages.without_tests > 1;
    let said = |package: &str, test: &str| -> &[String] {
        places
            .get(&(package.to_string(), test.to_string()))
            .map_or(&[], |&at| output[at].1.as_slice())
    };
    for ((package, test), said) in &failed_tests {
        let mut f = json_test_failure(test, said);
        if several {
            name_package(&mut f, package);
        }
        parsed.failures.push(f);
    }
    let mut explained: BTreeSet<&str> = BTreeSet::new();
    for (package, failed_build) in &failed_packages {
        let has_test = failed_tests.iter().any(|((p, _), _)| p == package);
        // A build failure whose errors were read, even without a `# pkg` to say whose.
        if has_test || broken.contains(package) || (*failed_build && build_errors) {
            continue;
        }
        let lines = said(package, "");
        let fail_line = lines.iter().find(|l| FAIL_PKG.is_match(l)).map_or("", String::as_str);
        let own: Vec<&str> = lines
            .iter()
            .map(String::as_str)
            .filter(|l| !l.trim().is_empty() && !EPILOGUE.is_match(l) && !FAIL_PKG.is_match(l))
            .collect();
        parsed.failures.push(package_failure(package, fail_line, &own));
        explained.insert(package);
    }
    // What other tests and packages printed, and the tests that were skipped.
    let failed: HashSet<(&str, &str)> = failed_tests
        .iter()
        .map(|((p, t), _)| (p.as_str(), t.as_str()))
        .collect();
    for ((package, test), said) in &output {
        if failed.contains(&(package.as_str(), test.as_str()))
            || (test.is_empty() && explained.contains(package.as_str()))
        {
            continue;
        }
        let news = said.iter().filter(|l| {
            !(l.trim().is_empty()
                || SAYS_NOTHING.is_match(l)
                || (PROGRESS.is_match(l) && !SKIPPED.is_match(l))
                || PLAIN_OK.is_match(l)
                || FAIL_PKG.is_match(l)
                || NO_TESTS.is_match(l))
        });
        parsed.printed.extend(news.cloned());
    }

    parsed.summary = packages.summary();
    parsed.read = read;
    if let Some(at) = closing {
        parsed.closed = true;
        parsed.trailing = lines[at + 1..]
            .iter()
            .any(|l| !l.trim().is_empty() && event(l).is_none() && !is_global_epilogue(l));
    }
    parsed
}

/// `example.com/a [example.com/a.test]` is the package `example.com/a`.
fn first_word(s: &str) -> &str {
    s.split_whitespace().next().unwrap_or("")
}

/// Adds one failure per compile or vet error in `lines`; returns how many.
fn read_build_errors(lines: &[&str], failures: &mut Vec<Failure>) -> usize {
    let mut count = 0;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        i += 1;
        if let Some(c) = BUILD.captures(line) {
            let detail = build_detail(lines, &mut i);
            failures.push(build_failure(&c, &detail));
            count += 1;
        }
    }
    count
}

/// A failing test of `go test -json`: its output without the progress lines, the
/// place from the first `file.go:line:` in it, the goroutines of a panic cut short.
fn json_test_failure(test: &str, output: &[String]) -> Failure {
    let said: Vec<&str> = output.iter().map(String::as_str).collect();
    let mut lines: Vec<String> = Vec::new();
    let mut i = 0;
    while i < said.len() {
        let line = said[i];
        i += 1;
        if PROGRESS.is_match(line) || FAILED.is_match(line) {
            continue;
        }
        lines.push(line.to_string());
        if PANIC.is_match(line) {
            let (report, end) = crash_report(&said, i - 1);
            lines.extend(report);
            i = end;
        }
    }
    let at = lines.iter().position(|l| LOCATED.is_match(l));
    let (file, line, message) = match at.and_then(|at| LOCATED.captures(&lines[at])) {
        Some(c) => (
            c.get(1).map_or("", |m| m.as_str()).to_string(),
            number(&c[2]),
            c.get(3).map_or("", |m| m.as_str()).to_string(),
        ),
        None => (
            String::new(),
            None,
            lines
                .iter()
                .map(|l| l.trim())
                .find(|l| !l.is_empty())
                .unwrap_or("")
                .to_string(),
        ),
    };
    let excerpt: Vec<String> = lines
        .iter()
        .enumerate()
        .filter(|(i, _)| Some(*i) != at)
        .map(|(_, l)| l.to_string())
        .collect();
    failure(&file, line, test, &message, &excerpt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{filter_for_proxy, filter_output, filter_with, FilterOptions};

    // Captured from go 1.27.4; the module path was shortened to /home/dev/shop and
    // GOROOT to /usr/local/go.
    const FAIL: &str = include_str!("../../testdata/go_fail.txt");
    const FAIL_V: &str = include_str!("../../testdata/go_fail_v.txt");
    const FAIL_JSON: &str = include_str!("../../testdata/go_fail_json.txt");
    const PASS: &str = include_str!("../../testdata/go_pass.txt");
    const PASS_JSON: &str = include_str!("../../testdata/go_pass_json.txt");
    const VET: &str = include_str!("../../testdata/go_vet.txt");
    const BUILD_ERR: &str = include_str!("../../testdata/go_build.txt");
    const SAME_NAME: &str = include_str!("../../testdata/go_same_name.txt");
    const SAME_NAME_V: &str = include_str!("../../testdata/go_same_name_v.txt");
    const SAME_NAME_JSON: &str = include_str!("../../testdata/go_same_name_json.txt");
    const NONE_RAN: &str = include_str!("../../testdata/go_none_ran.txt");
    const ALL_NONE: &str = include_str!("../../testdata/go_all_none.txt");
    const RACE: &str = include_str!("../../testdata/go_race.txt");
    const HANG: &str = include_str!("../../testdata/go_hang.txt");
    const HANG_JSON: &str = include_str!("../../testdata/go_hang_json.txt");

    /// The name without the package behind it.
    fn short(name: &str) -> &str {
        name.split(" (example.com/").next().unwrap_or(name)
    }

    fn by_name<'a>(failures: &'a [Failure], name: &str) -> &'a Failure {
        failures
            .iter()
            .find(|f| f.name == name || short(&f.name) == name)
            .unwrap_or_else(|| panic!("no failure named {name} in {failures:#?}"))
    }

    fn names(failures: &[Failure]) -> Vec<&str> {
        let mut names: Vec<&str> = failures.iter().map(|f| short(&f.name)).collect();
        names.sort_unstable();
        names
    }

    #[test]
    fn a_passing_run_is_one_line_and_closed() {
        assert_eq!(
            filter_output("go", PASS),
            (
                Vec::new(),
                "ok: 1 packages ok, 0 failed, 1 without test files".to_string()
            )
        );
        let parsed = parse(PASS);
        assert!(parsed.recognised && parsed.closed && !parsed.trailing);
        assert_eq!(
            filter_output("go", PASS_JSON),
            (
                Vec::new(),
                "ok: 1 packages ok, 0 failed, 1 without test files".to_string()
            )
        );
        let parsed = parse(PASS_JSON);
        assert!(parsed.recognised && parsed.closed && !parsed.trailing);
    }

    #[test]
    fn text_failures_build_errors_and_a_panic() {
        let parsed = parse(FAIL);
        assert!(parsed.recognised && parsed.closed && !parsed.trailing);
        assert_eq!(
            parsed.summary.as_deref(),
            Some("1 packages ok, 3 failed, 1 without test files")
        );
        assert_eq!(
            names(&parsed.failures),
            [
                "TestEmpty",
                "TestPanics",
                "TestTable",
                "TestTable/one",
                "TestTotal",
                "build",
                "build",
                "build",
                "panic in TestPanics"
            ]
        );
        let total = by_name(&parsed.failures, "TestTotal");
        assert_eq!((total.file.as_str(), total.line), ("cart_test.go", Some(7)));
        assert_eq!(total.message, "Total() = 3.01, want 3");
        assert_eq!(total.excerpt, "");
        let empty = by_name(&parsed.failures, "TestEmpty");
        assert_eq!(empty.excerpt, "second line of the message");
        let sub = by_name(&parsed.failures, "TestTable/one");
        assert_eq!((sub.file.as_str(), sub.line), ("cart_test.go", Some(26)));
        assert_eq!(sub.message, "got 1.01, want 1");
        // The parent has no message of its own; its block holds the subtest's lines.
        let parent = by_name(&parsed.failures, "TestTable");
        assert_eq!((parent.file.as_str(), parent.message.as_str()), ("", ""));
        assert!(parent.excerpt.contains("--- FAIL: TestTable/one"));

        let panic = by_name(&parsed.failures, "panic in TestPanics");
        assert_eq!(
            panic.message,
            "runtime error: index out of range [5] with length 3 [recovered, repanicked]"
        );
        assert!(panic.excerpt.starts_with("goroutine 35 [running]:"));
        assert!(panic.excerpt.contains("pricing_test.go:8"));
        assert!(panic.excerpt.lines().count() <= GOROUTINE_LINES);

        let builds: Vec<(&str, Option<u32>)> = parsed
            .failures
            .iter()
            .filter(|f| f.name == "build")
            .map(|f| (f.file.as_str(), f.line))
            .collect();
        assert_eq!(
            builds,
            [
                ("broken/broken.go", Some(4)),
                ("broken/broken.go", Some(8)),
                ("broken/broken.go", Some(9))
            ]
        );
        // The packages that failed are explained by their failures: no `FAIL pkg` entry.
        assert!(!parsed.failures.iter().any(|f| f.name.starts_with("FAIL ")));
    }

    #[test]
    fn verbose_output_before_the_fail_line_is_the_tests() {
        let parsed = parse(FAIL_V);
        assert!(parsed.recognised && parsed.closed && !parsed.trailing);
        let total = by_name(&parsed.failures, "TestTotal");
        assert_eq!((total.file.as_str(), total.line), ("cart_test.go", Some(7)));
        assert_eq!(total.message, "Total() = 3.01, want 3");
        let empty = by_name(&parsed.failures, "TestEmpty");
        assert_eq!(empty.excerpt, "second line of the message");
        let sub = by_name(&parsed.failures, "TestTable/one");
        assert_eq!((sub.line, sub.message.as_str()), (Some(26), "got 1.01, want 1"));
        let parent = by_name(&parsed.failures, "TestTable");
        assert!(!parent.excerpt.contains("PASS"), "{}", parent.excerpt);
        by_name(&parsed.failures, "panic in TestPanics");
        assert_eq!(
            parsed.summary.as_deref(),
            Some("1 packages ok, 2 failed, 1 without test files")
        );
    }

    #[test]
    fn json_events_give_the_same_failures() {
        let parsed = parse(FAIL_JSON);
        assert!(parsed.recognised && parsed.closed && !parsed.trailing);
        assert_eq!(
            parsed.summary.as_deref(),
            Some("1 packages ok, 3 failed, 1 without test files")
        );
        assert_eq!(
            names(&parsed.failures),
            [
                "TestEmpty",
                "TestPanics",
                "TestTable",
                "TestTable/one",
                "TestTotal",
                "build",
                "build",
                "build"
            ]
        );
        let total = by_name(&parsed.failures, "TestTotal");
        assert_eq!((total.file.as_str(), total.line), ("cart_test.go", Some(7)));
        assert_eq!(total.message, "Total() = 3.01, want 3");
        let empty = by_name(&parsed.failures, "TestEmpty");
        assert_eq!(empty.excerpt, "second line of the message");
        let panic = by_name(&parsed.failures, "TestPanics");
        assert!(panic.message.starts_with("panic: runtime error: index out of range"));
        assert!(panic.excerpt.contains("goroutine 35 [running]:"));
        let builds: Vec<Option<u32>> = parsed
            .failures
            .iter()
            .filter(|f| f.name == "build")
            .map(|f| f.line)
            .collect();
        assert_eq!(builds, [Some(4), Some(8), Some(9)]);
    }

    #[test]
    fn each_run_of_a_test_that_runs_often_has_its_own_lines() {
        let event = |action: &str, more: &str| {
            format!("{{\"Action\":\"{action}\",\"Package\":\"example.com/a\",\"Test\":\"TestFlaky\"{more}}}\n")
        };
        let say = |text: String| event("output", &format!(",\"Output\":\"{text}\\n\""));
        let run = |i: usize| {
            [
                event("run", ""),
                say("=== RUN   TestFlaky".into()),
                say(format!("    flaky_test.go:9: got {i}, want 0")),
                say("--- FAIL: TestFlaky (0.00s)".into()),
                event("fail", ",\"Elapsed\":0"),
            ]
            .concat()
        };
        let runs: String = (0..500).map(run).collect();
        let parsed = parse(&format!(
            "{runs}{{\"Action\":\"fail\",\"Package\":\"example.com/a\",\"Elapsed\":0.1}}\n"
        ));
        let messages: Vec<&str> = parsed.failures.iter().map(|f| f.message.as_str()).collect();
        let wanted: Vec<String> = (0..500).map(|i| format!("got {i}, want 0")).collect();
        assert_eq!(messages, wanted);
        assert!(
            parsed.failures.iter().all(|f| f.excerpt.is_empty()),
            "{:?}",
            parsed.failures[1]
        );
    }

    #[test]
    fn json_package_failure_without_a_test_and_trailing_text() {
        let raw = "{\"Action\":\"start\",\"Package\":\"example.com/a\"}\n\
                   {\"Action\":\"output\",\"Package\":\"example.com/a\",\"Output\":\"TestMain: setup failed: no database\\n\"}\n\
                   {\"Action\":\"output\",\"Package\":\"example.com/a\",\"Output\":\"FAIL\\texample.com/a\\t0.01s\\n\"}\n\
                   {\"Action\":\"fail\",\"Package\":\"example.com/a\",\"Elapsed\":0.01}\n\
                   report: 120 rows written\n";
        let parsed = parse(raw);
        assert_eq!(names(&parsed.failures), ["FAIL example.com/a"]);
        assert_eq!(parsed.failures[0].excerpt, "TestMain: setup failed: no database");
        assert!(parsed.closed && parsed.trailing);
        // Cut before the package's own event: never closed.
        let cut: String = raw.lines().take(3).map(|l| format!("{l}\n")).collect();
        assert!(!parse(&cut).closed);
    }

    #[test]
    fn a_package_that_fails_without_a_failed_test_is_named() {
        let raw = "ok  \texample.com/a\t0.01s\nsetup: cannot reach the database\nexit status 1\nFAIL\texample.com/b\t0.02s\nFAIL\n";
        let parsed = parse(raw);
        assert_eq!(names(&parsed.failures), ["FAIL example.com/b"]);
        assert_eq!(
            parsed.failures[0].excerpt,
            "setup: cannot reach the database\nexit status 1"
        );
        assert!(parsed.closed && !parsed.trailing);
    }

    #[test]
    fn a_run_cut_short_or_followed_by_another_program() {
        let cut = "=== RUN   TestA\n--- PASS: TestA (0.00s)\n=== RUN   TestB\n";
        let parsed = parse(cut);
        assert!(parsed.recognised && !parsed.closed && parsed.failures.is_empty());
        let after = format!("{PASS}starting the report server on :8080\n");
        let parsed = parse(&after);
        assert!(parsed.closed && parsed.trailing);
        let make = format!("{FAIL}make: *** [Makefile:3: test] Error 1\n");
        assert!(!parse(&make).trailing);
    }

    #[test]
    fn vet_and_build_output() {
        let (failures, text) = filter_output("go", VET);
        assert_eq!(failures.len(), 2);
        assert!(failures.iter().all(|f| f.name == "build" && f.file == "vetme/v.go"));
        assert!(
            text.starts_with("vetme/v.go\n  6: build: fmt.Sprintf format %d has arg \"three\" of wrong type string\n")
        );
        let parsed = parse(VET);
        assert!(!parsed.recognised && !parsed.closed);
        let prefixed = parse("# example.com/a\nvet: ./a.go:3:2: unreachable code\n");
        assert_eq!(prefixed.failures[0].name, "vet");
        assert_eq!(prefixed.failures[0].file, "./a.go");

        let (failures, _) = filter_output("go build ./...", BUILD_ERR);
        assert_eq!(failures.len(), 3);
        let detail =
            parse("x.go:3:9: cannot use x (variable of type int) as string value\n\thave int\n\twant string\nnext\n");
        assert_eq!(detail.failures[0].excerpt, "have int\nwant string");
    }

    #[test]
    fn jest_suite_lines_are_not_go_package_lines() {
        for line in ["FAIL src/cart.test.ts", "FAIL src/cart.test.ts (5.123 s)", "ok 1 - a"] {
            let parsed = parse(&format!("{line}\n"));
            assert!(!parsed.recognised && !parsed.closed, "{line}");
        }
    }

    #[test]
    fn many_failing_tests_are_all_named() {
        let mut raw = String::new();
        for i in 0..3000 {
            raw.push_str(&format!("=== RUN   TestOk{i}\n--- PASS: TestOk{i} (0.00s)\n"));
            if i % 10 == 0 {
                raw.push_str(&format!(
                    "=== RUN   TestBad{i}\n    x_test.go:{i}: got 1, want 2\n--- FAIL: TestBad{i} (0.00s)\n"
                ));
            }
        }
        raw.push_str("FAIL\nFAIL\texample.com/shop\t0.512s\nFAIL\n");
        let failed = FilterOptions {
            passed: Some(false),
            ..FilterOptions::default()
        };
        let (failures, text) = filter_with("go test ./...", &raw, &failed);
        assert_eq!(failures.len(), 300);
        for i in (0..3000).step_by(10) {
            assert!(text.contains(&format!("{i}: TestBad{i}")), "lost TestBad{i}");
        }
        assert!(text.len() < raw.len() / 5);
        let proxy = filter_for_proxy("go", &raw, &failed);
        assert!(proxy.closed && !proxy.trailing && proxy.recognised);
        // One package: the command names it.
        assert_eq!(failures[0].name, "TestBad0");
    }

    fn read(raw: &str) -> crate::ProxyFiltered {
        filter_for_proxy("go", raw, &FilterOptions::default())
    }

    #[test]
    fn a_test_name_says_its_package_when_there_are_several() {
        for raw in [SAME_NAME, SAME_NAME_V, SAME_NAME_JSON] {
            let got = read(raw);
            assert!(
                got.text
                    .contains("cart_test.go\n  7: TestNew (example.com/shop/cart): Total() = 6.00, want 7\n"),
                "{}",
                got.text
            );
            assert!(
                got.text
                    .contains("store_test.go\n  10: TestNew (example.com/shop/store): New() = 1, want 2\n"),
                "{}",
                got.text
            );
            // A message with a blank line is one message.
            let diff = by_name(&got.failures, "TestDiff");
            assert_eq!(diff.excerpt, "expected: 1\n\nDiff:\n-1\n+2");
        }
    }

    #[test]
    fn what_tests_printed_and_why_they_were_skipped_is_shown() {
        let printed = "DEBUG item 0: total=1.00\nDEBUG item 1: total=3.00\nDEBUG item 2: total=6.00\n";
        let got = read(SAME_NAME);
        assert!(
            got.with_others().ends_with(&format!(
                "summary: 1 packages ok, 2 failed, 0 without test files\nalso printed:\n{printed}"
            )),
            "{}",
            got.with_others()
        );
        let skipped = "    store_test.go:16: needs DATABASE_URL\n--- SKIP: TestDatabase (0.00s)\n    store_test.go:21: three rows\n";
        let got = read(SAME_NAME_V).with_others();
        assert!(got.ends_with(&format!("also printed:\n{printed}{skipped}")), "{got}");
        // In JSON the prints of a failing test stand under it.
        let got = read(SAME_NAME_JSON);
        assert!(by_name(&got.failures, "TestNew")
            .excerpt
            .contains("DEBUG item 2: total=6.00"));
        assert_eq!(got.others.join("\n") + "\n", skipped);
        // Nothing but progress and package lines: nothing more to show.
        for raw in [PASS, PASS_JSON, NONE_RAN, ALL_NONE] {
            assert_eq!(read(raw).others, Vec::<String>::new(), "{raw}");
        }
        let coverage = "ok  \texample.com/shop/util\t0.687s\tcoverage: 81.2% of statements\n";
        assert_eq!(read(coverage).others, [coverage.trim_end()]);
    }

    #[test]
    fn packages_in_which_no_test_ran_are_counted() {
        assert_eq!(
            read(NONE_RAN).text,
            "ok: 3 packages ok, 0 failed, 0 without test files; 2 of the ok packages ran no test"
        );
        assert_eq!(
            read(ALL_NONE).text,
            "ok: no test ran; 3 packages ok, 0 failed, 0 without test files"
        );
        let json = "{\"Action\":\"start\",\"Package\":\"example.com/a\"}\n\
                    {\"Action\":\"output\",\"Package\":\"example.com/a\",\"Output\":\"testing: warning: no tests to run\\n\"}\n\
                    {\"Action\":\"output\",\"Package\":\"example.com/a\",\"Output\":\"PASS\\n\"}\n\
                    {\"Action\":\"output\",\"Package\":\"example.com/a\",\"Output\":\"ok  \\texample.com/a\\t0.2s [no tests to run]\\n\"}\n\
                    {\"Action\":\"pass\",\"Package\":\"example.com/a\",\"Elapsed\":0.2}\n";
        assert_eq!(
            read(json).text,
            "ok: no test ran; 1 packages ok, 0 failed, 0 without test files"
        );
        assert_eq!(read(json).others, Vec::<String>::new());
    }

    #[test]
    fn a_race_is_shown_with_the_test_it_failed() {
        let got = read(RACE);
        assert_eq!(got.failures.len(), 1, "{}", got.text);
        let f = &got.failures[0];
        assert_eq!(f.name, "TestParallelGet (example.com/shop/cache)");
        // Not a place in Go's own `testing.go`.
        assert_eq!((f.file.as_str(), f.line), ("", None));
        assert_eq!(f.message, "race detected during execution of test");
        assert_eq!(f.excerpt.matches("WARNING: DATA RACE").count(), 2);
        assert!(
            f.excerpt.contains("/home/dev/shop/cache/cache.go:6 +0x90"),
            "{}",
            f.excerpt
        );
        assert!(f.excerpt.contains("Previous write at"), "{}", f.excerpt);
        assert_eq!(got.others, Vec::<String>::new());
        // Without a failing test the report is the reason of its package.
        let main: String = RACE
            .lines()
            .filter(|l| !l.contains("--- FAIL") && !l.contains("testing.go:1867"))
            .map(|l| format!("{l}\n"))
            .collect();
        let got = read(&main);
        assert_eq!(got.failures[0].name, "data race (example.com/shop/cache)");
        assert!(got.failures[0].excerpt.contains("cache.go:6"));
    }

    #[test]
    fn a_test_that_hangs_is_shown_where_it_waits() {
        for raw in [HANG, HANG_JSON] {
            let got = read(raw);
            let f = by_name(
                &got.failures,
                if raw == HANG { "panic in TestHangs" } else { "TestHangs" },
            );
            assert!(f.message.ends_with("test timed out after 1s"), "{}", f.message);
            assert!(f.excerpt.contains("example.com/shop/slow.Wait(...)"), "{}", f.excerpt);
            assert!(
                f.excerpt.contains("/home/dev/shop/slow/slow_test.go:7 +0x38"),
                "{}",
                f.excerpt
            );
            assert!(
                !f.excerpt.contains("startAlarm") && !f.excerpt.contains("_testmain.go"),
                "{}",
                f.excerpt
            );
            assert!(f.excerpt.ends_with("(2 more goroutines)"), "{}", f.excerpt);
            assert_eq!(got.others, Vec::<String>::new());
        }
        // Paths cut by `-trimpath`: a package of one's own is known by the dot in its name.
        let trimmed = HANG
            .replace("/usr/local/go/src/", "")
            .replace("/home/dev/shop", "example.com/shop");
        let got = read(&trimmed);
        assert!(
            got.failures[0].excerpt.contains("example.com/shop/slow/slow_test.go:7"),
            "{}",
            got.text
        );
        assert!(got.failures[0].excerpt.ends_with("(2 more goroutines)"));
    }

    #[test]
    fn a_failing_example_says_what_came_and_what_should_have() {
        let printed: String = (0..120)
            .map(|n| format!("loaded order {n} of the customer from the fixture file\n"))
            .collect();
        let raw = format!(
            "{printed}--- FAIL: Example_total (0.00s)\ngot:\n3.01\nwant:\n3.00\n--- FAIL: Example_tax (0.00s)\ngot:\n0.19\nwant:\n0.20\nFAIL\nexit status 1\nFAIL\texample.com/shop\t0.215s\nFAIL\n"
        );
        let got = read(&raw);
        let said: Vec<(&str, &str)> = got
            .failures
            .iter()
            .map(|f| (f.name.as_str(), f.excerpt.as_str()))
            .collect();
        assert_eq!(
            said,
            [
                ("Example_tax", "got:\n0.19\nwant:\n0.20"),
                ("Example_total", "got:\n3.01\nwant:\n3.00")
            ],
            "{}",
            got.text
        );
        assert!(!got.others.iter().any(|l| l == "want:"), "{:?}", got.others);
    }

    #[test]
    fn what_comes_after_a_failed_example_is_not_its_own() {
        let logged = |n: usize| match n {
            200 => "2026/12/21 10:00:00 ERROR no rate for the order\n".to_string(),
            _ => format!("2026/12/21 10:00:00 loaded order {n}\n"),
        };
        let logged: String = (0..400).map(logged).collect();
        let failed = "--- FAIL: Example_total (0.00s)\ngot:\npanic: as it was printed\n3.01\nwant:\n3.00\n";
        let end = "FAIL\nexit status 1\nFAIL\texample.com/shop\t0.215s\nFAIL\n";
        let got = read(&format!("{failed}{logged}{end}"));
        assert_eq!(got.failures.len(), 1, "{}", got.text);
        let excerpt = &got.failures[0].excerpt;
        assert!(
            excerpt.starts_with("got:\npanic: as it was printed\n3.01\nwant:\n3.00\n"),
            "{excerpt}"
        );
        assert_eq!(excerpt.lines().count(), 2 * EXAMPLE_LINES + 1, "{excerpt}");
        assert!(
            got.with_others().contains("ERROR no rate for the order\n"),
            "{}",
            got.text
        );

        // A crash in what a later one left running.
        let crash =
            "panic: no rate\n\ngoroutine 7 [running]:\nexample.com/shop.rate(0x7)\n\t/home/dev/shop/rate.go:7 +0x10\n";
        let got = read(&format!("{failed}{crash}{end}"));
        assert_eq!(got.failures.len(), 2, "{}", got.text);
        let of = |name: &str| got.failures.iter().find(|f| f.name.starts_with(name)).unwrap();
        assert_eq!(
            of("Example_total").excerpt,
            "got:\npanic: as it was printed\n3.01\nwant:\n3.00"
        );
        assert_eq!(of("panic").message, "no rate");
        assert!(of("panic").excerpt.contains("rate.go:7"));
    }

    #[test]
    fn a_fatal_error_shows_every_goroutine_of_ones_own() {
        let goroutine = |n: usize, file: &str| {
            format!("goroutine {n} [chan receive]:\nexample.com/a.work(0x{n})\n\t/home/dev/a/{file}:{n} +0x10\ntesting.tRunner(0x1, 0x2)\n\t/usr/local/go/src/testing/testing.go:2195 +0xc4\n\n")
        };
        let raw = format!(
            "fatal error: all goroutines are asleep - deadlock!\n\n{}{}exit status 2\nFAIL\texample.com/a\t0.3s\nFAIL\n",
            goroutine(1, "a.go"),
            goroutine(7, "b.go")
        );
        let got = read(&raw);
        assert_eq!(got.failures.len(), 1, "{}", got.text);
        assert_eq!(got.failures[0].name, "fatal error");
        assert_eq!(got.failures[0].message, "all goroutines are asleep - deadlock!");
        assert!(got.failures[0].excerpt.contains("a.go:1") && got.failures[0].excerpt.contains("b.go:7"));
        assert_eq!(got.others, Vec::<String>::new());
    }
}
