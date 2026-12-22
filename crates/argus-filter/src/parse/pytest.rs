//! pytest.
//!
//! The "short test summary info" block is the authoritative list of what failed: one
//! `FAILED <node id> - <message>` or `ERROR <node id>` line per test. The `FAILURES`
//! and `ERRORS` sections above it hold one traceback block per test, which gives the
//! line and the excerpt. Either can be missing (`-rN`, `--tb=no`, a run cut short), so
//! each is used alone when the other is absent.
//!
//! What a failing test printed (`Captured stdout call`) is in no failure: those lines are
//! left among the ones not read, under the title of their test.

use super::{closing_state, mark, number, pattern, Parsed};
use crate::format::{clip_lines, failure};
use crate::Failure;
use std::collections::{HashMap, HashSet};

pattern!(SECTION, r"^={2,} (.+?) ={2,}$");
pattern!(BLOCK, r"^_{2,} (.+?) _{2,}$");
pattern!(ENTRY, r"^(FAILED|ERROR) (.+)$");
pattern!(
    TALLY,
    r"^(?:\d+ (?:subtests )?[a-z]+(?:, )?)+ in [0-9.]+s(?: \([0-9:]+\))?$|^no tests ran in [0-9.]+s(?: \([0-9:]+\))?$"
);
// What failed in a tally: `2 failed, 5 passed, 1 error`, `3 subtests failed`.
pattern!(FAILED_COUNT, r"\b(\d+) (?:subtests )?(?:failed|errors?)\b");
pattern!(TIMING, r" in [0-9.]+s(?: \([0-9:]+\))?$");
// `tests/test_cart.py:14: AssertionError`, `tests/test_cart.py:14: in test_x`, `/abs/test_x.py:40`
pattern!(LOCATION, r"^([^\s:][^:]*):(\d+)(?::(?: (.*))?)?$");
pattern!(NATIVE_FRAME, r#"^\s*File "(.+)", line (\d+)"#);
pattern!(CAPTURED, r"^-{2,} (?:Captured|generated) .* -{2,}$");
pattern!(VERBOSE, r"^(\S+::\S.*?) (?:FAILED|ERROR)(?:\s+\[\s*\d+%\])?$");
// Lines that say only what runs and what passed: the session's header, a dot for each
// test (`,`, `u` and `-` for a subtest), `tests/test_a.py::test_x PASSED`. Not a skipped
// test, which has its reason.
pattern!(
    PROGRESS,
    r"^(?:platform |rootdir: |configfile: |inifile: |testpaths: |cachedir: |plugins: |metadata: |asyncio: mode=|collecting |collected \d+ items?|bringing up nodes|created: \d+/\d+ workers|\d+ workers? \[|scheduling tests via |gw\d+ [\[IC]|(?:\S+ )?[.FEsxXR]+(?:\s*\[\s*\d+%\])?$|(?:\S+\.py )?[.,uFEsxXR-]+\s*\[\s*\d+%\]$|\S+\.py [.,uFEsxXR][.,uFEsxXR-]*$|\S+::\S.*? PASSED(?:\s+\[\s*\d+%\])?$|\S+\.py::\S+\s*$|\[gw\d+\] \[\s*\d+%\] (?:PASSED|FAILED|ERROR) )"
);
// Why the run ended before its end: `!!! stopping after 1 failures !!!`.
pattern!(STOPPED, r"^!{2,} (.+?) !{2,}$");
// In the warnings summary: `  /home/dev/shop/a.py:12: DeprecationWarning: use b()`, under
// the tests it came from.
pattern!(
    WARNING,
    r"^  (\S.*?):(\d+): ((?:[\w.]+)?(?:Warning|Error|Exception)\b.*)$"
);
// A bad command line. psql and unittest start their errors like this too.
pattern!(USAGE, r"^ERROR: (.+)$");
// unittest puts one above the name of a test that failed.
pattern!(RULE, r"^={5,}$");
// The last line of a failed doctest, below what was expected and what came.
pattern!(DOCTEST, r"^\S.*:\d+: (?:DocTestFailure|UnexpectedException)$");
pattern!(STATEMENT, r"^\d* *>>> ");
// `rootdir: /home/dev/shop` (older versions add `, configfile: ...` on the same line)
pattern!(ROOTDIR, r"^rootdir: (.+?)(?:, .*)?$");
// `<shop.cart.Cart object at 0x7f3c1a2b4d10>`: the address is different on every run.
pattern!(ADDRESS, r" at 0x[0-9a-fA-F]+>");
pattern!(
    EXCEPTION_LINE,
    r"^(?:assert\b|[\w.]*(?:Error|Exception|Warning|Exit|Interrupt|Failed)\b)"
);

// The closing tally, with or without the `=` rule around it. A number comes before the
// word, so `== warnings summary ==` is not taken for it.
pattern!(
    CLOSE_RULED,
    r"^=+ (?:.*\b\d+ (?:passed|failed|errors?|skipped|xfailed|xpassed|deselected|warnings?)\b|no tests ran\b).*=+\s*$"
);
pattern!(
    CLOSE_QUIET,
    r"^(?:\d+ (?:passed|failed|errors?|skipped|xfailed|xpassed|deselected|warnings?)\b.*|no tests ran) in [\d.]+s"
);

const INTERNAL: &str = "INTERNALERROR>";

#[derive(PartialEq)]
enum Section {
    Other,
    Tracebacks,
    Short,
    Warnings,
}

struct Block<'a> {
    /// The line its title is on; its lines follow.
    at: usize,
    title: &'a str,
    lines: Vec<&'a str>,
    used: bool,
}

/// What one traceback block says about its failure.
#[derive(Default)]
struct Digest {
    line: Option<u32>,
    first_path: Option<String>,
    error: Option<String>,
    excerpt: Vec<String>,
}

pub(crate) fn parse(text: &str) -> Parsed {
    let lines: Vec<&str> = text.lines().collect();
    let mut section = Section::Other;
    let mut session = false;
    let mut rootdir: Option<&str> = None;
    let mut tally: Option<&str> = None;
    let mut blocks: Vec<Block> = Vec::new();
    let mut entries: Vec<(&str, &str)> = Vec::new();
    let mut verbose: Vec<&str> = Vec::new();
    let mut internal: Vec<&str> = Vec::new();
    let mut failures: Vec<Failure> = Vec::new();
    let mut warnings: Vec<Failure> = Vec::new();
    let mut stopped: Vec<&str> = Vec::new();
    let mut read = vec![false; lines.len()];
    mark(&mut read, &lines, &[&PROGRESS, &VERBOSE]);
    // How many of the failures are errors of the command line.
    let mut usage = 0;
    // Where the paragraph being read starts, and up to where the warnings' lines are read.
    let (mut paragraph, mut warned) = (0, 0);

    for (i, line) in lines.iter().copied().enumerate() {
        if line.trim().is_empty() || SECTION.is_match(line) {
            paragraph = i + 1;
        }
        if let Some(c) = SECTION.captures(line) {
            let title = c.get(1).map_or("", |m| m.as_str());
            if TALLY.is_match(title) {
                tally = Some(title);
                section = Section::Other;
                read[i] = true;
                continue;
            }
            section = match title {
                "FAILURES" | "ERRORS" => Section::Tracebacks,
                t if t.starts_with("short test summary") => Section::Short,
                t if t.starts_with("warnings summary") => Section::Warnings,
                _ => Section::Other,
            };
            let starts = title.starts_with("test session starts");
            session |= starts;
            // A section of another kind (coverage, durations, a plugin's) is shown.
            read[i] = starts || section != Section::Other;
            continue;
        }
        // With `-q` the closing tally has no `=` rule around it.
        if TALLY.is_match(line) {
            tally = Some(line);
            section = Section::Other;
            read[i] = true;
            continue;
        }
        if let Some(rest) = line.strip_prefix(INTERNAL) {
            internal.push(rest.strip_prefix(' ').unwrap_or(rest));
            read[i] = true;
            continue;
        }
        if let Some(c) = STOPPED.captures(line) {
            stopped.extend(c.get(1).map(|m| m.as_str()));
            read[i] = true;
            continue;
        }
        match section {
            Section::Tracebacks => {
                if let Some(c) = BLOCK.captures(line) {
                    blocks.push(Block {
                        at: i,
                        title: c.get(1).map_or("", |m| m.as_str()),
                        lines: Vec::new(),
                        used: false,
                    });
                } else if let Some(block) = blocks.last_mut() {
                    block.lines.push(line);
                }
            }
            Section::Warnings => {
                if line.starts_with("-- Docs: ") {
                    read[i] = true;
                    section = Section::Other;
                } else if let Some(c) = WARNING.captures(line) {
                    // The lines under it up to the next blank one are the rest of the
                    // message and the statement; those above it are the tests.
                    if i >= warned {
                        warned = i + lines[i..].iter().take_while(|l| !l.trim().is_empty()).count();
                        read[paragraph..warned].fill(true);
                    }
                    // The category does not say what to do: each message is its own rule.
                    warnings.push(failure(
                        strip_root(&c[1], rootdir),
                        number(&c[2]),
                        "warning",
                        &c[3],
                        &[],
                    ));
                }
            }
            Section::Short => {
                if let Some(c) = ENTRY.captures(line) {
                    read[i] = true;
                    let part = |n: usize| c.get(n).map_or("", |m| m.as_str());
                    entries.push((part(1), part(2)));
                }
            }
            Section::Other => {
                if let Some(c) = VERBOSE.captures(line) {
                    verbose.push(c.get(1).map_or("", |m| m.as_str()));
                } else if let Some(c) = ROOTDIR.captures(line) {
                    rootdir = c.get(1).map(|m| m.as_str());
                } else if let Some(c) = USAGE
                    .captures(line)
                    // unittest puts another rule under the name and what the test says of itself.
                    .filter(|_| !(i > 0 && RULE.is_match(lines[i - 1])))
                    .filter(|_| !lines.get(i + 1).is_some_and(|l| l.starts_with("-----")))
                {
                    // A bad command line or a missing path: the lines below say which.
                    let detail: Vec<String> = lines[i + 1..]
                        .iter()
                        .take_while(|l| !l.trim().is_empty())
                        .take(5)
                        .map(|l| l.to_string())
                        .collect();
                    read[i..=i + detail.len()].fill(true);
                    failures.push(failure("", None, "pytest", &c[1], &detail));
                    usage += 1;
                }
            }
        }
    }

    for block in &blocks {
        let end = block.at + 1 + block.lines.len();
        match block.lines.iter().position(|l| CAPTURED.is_match(l)) {
            // The title stays with what its test printed.
            Some(captured) => read[block.at + 1..block.at + 1 + captured].fill(true),
            None => read[block.at..end].fill(true),
        }
    }

    // 1. The summary lines, each completed from its traceback block.
    let titles = known(blocks.iter().map(|b| b.title));
    let mut places: HashMap<&str, Vec<usize>> = HashMap::new();
    for (i, block) in blocks.iter().enumerate() {
        places.entry(block.title).or_default().push(i);
    }
    let mut seen: HashSet<(&str, &str)> = HashSet::new();
    for (kind, entry) in &entries {
        let (node_id, message) = split_entry(entry, &titles);
        if !seen.insert((*kind, node_id)) {
            continue;
        }
        let (file, rest) = match node_id.split_once("::") {
            Some((file, rest)) => (file, Some(rest)),
            None => (node_id, None),
        };
        let digest = pick(&mut blocks, &places, kind, file, rest)
            .map(|block| digest(&block.lines, file))
            .unwrap_or_default();
        // The summary cuts messages at the terminal width; the traceback has them whole.
        let message = match (message, &digest.error) {
            (Some(m), _) if !m.is_empty() && !m.ends_with("...") => m.to_string(),
            (_, Some(e)) => e.clone(),
            (m, None) => m.unwrap_or("").to_string(),
        };
        let message = ADDRESS.replace_all(&message, ">");
        failures.push(failure(file, digest.line, node_id, &message, &digest.excerpt));
    }

    // 2. Blocks no summary line claimed.
    for block in blocks.iter().filter(|b| !b.used) {
        let collecting = block.title.strip_prefix("ERROR collecting ");
        let first = digest(&block.lines, "");
        // Some locations are absolute; node ids are relative to the root directory.
        let located = first.first_path.as_deref().map(|p| strip_root(p, rootdir).to_string());
        let file = collecting.map(str::to_string).or(located).unwrap_or_default();
        let name = match collecting {
            Some(path) => path.to_string(),
            None if file.is_empty() => block.title.to_string(),
            None => format!("{file}::{}", node_tail(block.title)),
        };
        let digest = digest(&block.lines, &file);
        failures.push(failure(
            &file,
            digest.line,
            &name,
            digest.error.as_deref().unwrap_or(""),
            &digest.excerpt,
        ));
    }

    // 3. No summary and no tracebacks (`--tb=no -rN -v`): the progress lines.
    if failures.is_empty() {
        for node_id in &verbose {
            let file = node_id.split_once("::").map_or("", |(file, _)| file);
            failures.push(failure(file, None, node_id, "", &[]));
        }
    }

    // A crash inside pytest or a plugin: there is no test to blame.
    if let Some(last) = internal.iter().rev().find(|l| !l.trim().is_empty()) {
        let trace: Vec<String> = internal.iter().map(|l| l.to_string()).collect();
        failures.push(failure("", None, "INTERNALERROR", last, &clip_lines(trace, 0, 8)));
    }

    let reported = tally.map(|t| {
        let counts = FAILED_COUNT.captures_iter(t);
        counts.filter_map(|c| c[1].parse::<usize>().ok()).sum()
    });
    let (closed, trailing) = closing_state(text, &[&CLOSE_RULED, &CLOSE_QUIET], &[]);
    let mut summary: Vec<String> = tally.map(|t| TIMING.replace(t, "").into_owned()).into_iter().collect();
    summary.extend(stopped.iter().map(|s| s.to_string()));
    Parsed {
        recognised: session || tally.is_some() || !blocks.is_empty() || !entries.is_empty() || failures.len() > usage,
        // Stopped before its end, and nothing that failed says why (Ctrl-C).
        partial: !stopped.is_empty() && failures.is_empty(),
        summary: (!summary.is_empty()).then(|| summary.join("; ")),
        reported,
        failures,
        warnings,
        warnings_inform: true,
        closed,
        trailing,
        read,
        ..Parsed::default()
    }
}

/// Splits `<node id> - <message>` of a summary line. A parameter id may hold the
/// separator itself (`test_x[a - b] - assert 1 == 2`), so with parameters the node id
/// runs to a `]`: the one that gives the title of a traceback block when there is such
/// a block, the first one otherwise.
fn split_entry<'a>(rest: &'a str, titles: &HashSet<&str>) -> (&'a str, Option<&'a str>) {
    const SEPARATOR: &str = " - ";
    let Some(first) = rest.find(SEPARATOR) else {
        return (rest, None);
    };
    let at = |i: usize| (&rest[..i], Some(&rest[i + SEPARATOR.len()..]));
    if !rest[..first].contains('[') {
        return at(first);
    }
    let after_bracket: Vec<usize> = rest
        .match_indices(SEPARATOR)
        .map(|(i, _)| i)
        .filter(|&i| rest[..i].ends_with(']'))
        .collect();
    let has_block = |node_id: &str| {
        node_id
            .split_once("::")
            .is_some_and(|(_, tail)| titles.contains(block_title(tail).as_str()))
    };
    if let Some(&i) = after_bracket.iter().find(|&&i| has_block(&rest[..i])) {
        return at(i);
    }
    if rest.ends_with(']') && (after_bracket.is_empty() || has_block(rest)) {
        return (rest, None);
    }
    at(after_bracket.first().copied().unwrap_or(first))
}

/// The titles, and what each is of: `test_x` for `ERROR at setup of test_x`.
fn known<'a>(titles: impl Iterator<Item = &'a str>) -> HashSet<&'a str> {
    let of = |title: &'a str| title.match_indices(" of ").map(move |(at, of)| &title[at + of.len()..]);
    titles
        .flat_map(|title| std::iter::once(title).chain(of(title)))
        .collect()
}

/// Finds the traceback block of a summary line by the title pytest gives it: the node
/// id without its file, with `.` between class and function. Two files can have a test
/// of the same name, so a block that mentions the file wins. `places` has the blocks of
/// each title.
fn pick<'b, 'a>(
    blocks: &'b mut [Block<'a>],
    places: &HashMap<&str, Vec<usize>>,
    kind: &str,
    file: &str,
    rest: Option<&str>,
) -> Option<&'b mut Block<'a>> {
    let titles: Vec<String> = match (kind, rest) {
        ("ERROR", None) => vec![format!("ERROR collecting {file}")],
        ("ERROR", Some(rest)) => {
            let title = block_title(rest);
            vec![
                format!("ERROR at setup of {title}"),
                format!("ERROR at teardown of {title}"),
                title,
            ]
        }
        (_, Some(rest)) => vec![block_title(rest), format!("[doctest] {rest}")],
        (_, None) => vec![file.to_string()],
    };
    let mut free: Vec<usize> = titles
        .iter()
        .filter_map(|title| places.get(title.as_str()))
        .flatten()
        .copied()
        .filter(|&i| !blocks[i].used)
        .collect();
    free.sort_unstable();
    let index = free
        .iter()
        .copied()
        .find(|&i| blocks[i].lines.iter().any(|l| l.contains(file)))
        .or(free.first().copied())?;
    blocks[index].used = true;
    Some(&mut blocks[index])
}

/// `TestCheckout::test_rejects[a::b]` -> `TestCheckout.test_rejects[a::b]`.
fn block_title(rest: &str) -> String {
    let (head, params) = split_params(rest);
    format!("{}{params}", head.replace("::", "."))
}

/// `TestCheckout.test_rejects[1.5]` -> `TestCheckout::test_rejects[1.5]`; the setup and
/// teardown prefixes are not part of the node id.
fn node_tail(title: &str) -> String {
    let title = title
        .strip_prefix("ERROR at setup of ")
        .or_else(|| title.strip_prefix("ERROR at teardown of "))
        .unwrap_or(title);
    let (head, params) = split_params(title);
    format!("{}{params}", head.replace('.', "::"))
}

/// Splits a test name from its parameter id, which may itself contain `.` or `::`.
fn split_params(name: &str) -> (&str, &str) {
    match name.find('[') {
        Some(i) => name.split_at(i),
        None => (name, ""),
    }
}

/// Frames in the standard library or in installed packages: on the way to the error,
/// not where the change is.
fn is_library(path: &str) -> bool {
    path.starts_with('<')
        || ["site-packages/", "dist-packages/", "/lib/python", "lib/python3"]
            .iter()
            .any(|part| path.contains(part))
}

fn strip_root<'a>(path: &'a str, rootdir: Option<&str>) -> &'a str {
    rootdir
        .and_then(|root| path.strip_prefix(root))
        .and_then(|rest| rest.strip_prefix('/'))
        .unwrap_or(path)
}

fn same_file(a: &str, b: &str) -> bool {
    !a.is_empty() && !b.is_empty() && (a == b || a.ends_with(&format!("/{b}")) || b.ends_with(&format!("/{a}")))
}

/// Keeps the lines of a traceback that carry the failure: the failing statements
/// (`>`), the error (`E`), and where each frame is. Source context and local variables
/// are dropped; what the test printed is not part of the traceback.
fn digest(lines: &[&str], file: &str) -> Digest {
    let mut kept: Vec<String> = Vec::new();
    let mut locations: Vec<(String, u32)> = Vec::new();
    let mut errors: Vec<String> = Vec::new();
    // `--tb=short` and `--tb=native` print the statement under its location; the value
    // says whether that statement is worth keeping.
    let mut statement: Option<bool> = None;
    // Where the lines of the frame being read start in `kept`.
    let mut frame_start = 0;
    let body: Vec<&str> = lines.iter().copied().take_while(|l| !CAPTURED.is_match(l)).collect();

    for line in &body {
        if let Some(keep) = statement.take() {
            if line.starts_with(' ') {
                if keep {
                    kept.push(line.to_string());
                }
                continue;
            }
        }
        let line = &ADDRESS.replace_all(line, ">");
        let frame = LOCATION
            .captures(line)
            .map(|c| (c, false))
            .or_else(|| NATIVE_FRAME.captures(line).map(|c| (c, true)));
        if *line == "E" || line.starts_with("E ") {
            let text = line[1..].trim();
            // A syntax error names its place inside the error text.
            if let Some(c) = NATIVE_FRAME.captures(text) {
                locations.extend(number(&c[2]).map(|n| (c[1].to_string(), n)));
            }
            errors.push(text.to_string());
            kept.push(line.to_string());
        } else if line.starts_with('>') {
            kept.push(line.to_string());
        } else if let Some((c, native)) = frame {
            let statement_follows = native || c.get(3).is_some_and(|m| m.as_str().starts_with("in "));
            if is_library(&c[1]) {
                // A frame inside a dependency: its statements (`>` above the location in
                // the long format) go, the error lines stay.
                let mut at = 0;
                kept.retain(|l| {
                    at += 1;
                    at <= frame_start || !l.starts_with('>')
                });
                statement = statement_follows.then_some(false);
            } else {
                locations.extend(number(&c[2]).map(|n| (c[1].to_string(), n)));
                kept.push(line.to_string());
                statement = statement_follows.then_some(true);
            }
            frame_start = kept.len();
        }
    }
    // Nothing of a traceback, or a doctest: all of it, cut in the middle when it is long.
    let shortened = |lines: &[&str]| {
        let said = lines.iter().filter(|l| !l.trim().is_empty());
        clip_lines(said.map(|l| l.to_string()).collect(), 3, 9)
    };
    let failed: Vec<usize> = (0..body.len()).filter(|&k| DOCTEST.is_match(body[k])).collect();
    let excerpt = match failed.as_slice() {
        [] if !kept.is_empty() => clip_lines(kept, 3, 9),
        [] | [_] => shortened(&body),
        // `--doctest-continue-on-failure`: one below the other, and above each the text up to
        // it once more. Its own lines start at the last statement.
        _ => {
            let starts = std::iter::once(0).chain(failed.iter().map(|end| end + 1));
            let one = |(start, end): (usize, &usize)| {
                let lines = &body[start..=*end];
                let statement = lines.iter().rposition(|l| STATEMENT.is_match(l));
                shortened(&lines[statement.unwrap_or(0)..])
            };
            starts.zip(&failed).flat_map(one).collect()
        }
    };
    Digest {
        // The deepest frame inside the test's own file is where the test failed.
        line: locations
            .iter()
            .rev()
            .find(|(p, _)| same_file(p, file))
            .map(|(_, n)| *n),
        first_path: locations.first().map(|(p, _)| p.clone()),
        error: errors
            .iter()
            .find(|e| EXCEPTION_LINE.is_match(e))
            .or(errors.first())
            .cloned(),
        excerpt,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{filter_for_proxy, filter_output, FilterOptions};

    const PASS: &str = include_str!("../../testdata/pytest_pass.txt");
    const FAIL_LONG: &str = include_str!("../../testdata/pytest_fail_long.txt");
    const FAIL_SHORT: &str = include_str!("../../testdata/pytest_fail_short.txt");
    const COLLECT: &str = include_str!("../../testdata/pytest_collect_error.txt");
    const USAGE_ERROR: &str = include_str!("../../testdata/pytest_usage_error.txt");
    const INTERNAL_ERROR: &str = include_str!("../../testdata/pytest_internal_error.txt");

    fn by_name<'a>(failures: &'a [Failure], name: &str) -> &'a Failure {
        failures
            .iter()
            .find(|f| f.name == name)
            .unwrap_or_else(|| panic!("no failure named {name}"))
    }

    #[test]
    fn passing_run_is_one_line() {
        let (failures, text) = filter_output("pytest", PASS);
        assert!(failures.is_empty());
        assert_eq!(text, "ok: 12 passed");
    }

    #[test]
    fn long_tracebacks_name_every_failure_and_error() {
        let parsed = parse(FAIL_LONG);
        assert_eq!(parsed.reported, Some(5));
        assert_eq!(parsed.summary.as_deref(), Some("4 failed, 3 passed, 1 error"));
        assert_eq!(parsed.failures.len(), 5);

        let plain = by_name(&parsed.failures, "tests/test_cart.py::test_total_rounds");
        assert_eq!(plain.file, "tests/test_cart.py");
        assert_eq!(plain.line, Some(14));
        assert_eq!(plain.message, "assert 1.0 == 1.01");
        assert!(plain
            .excerpt
            .starts_with(">       assert cart.total() == 1.01\nE       assert 1.0 == 1.01\n"));
        assert!(plain.excerpt.ends_with("tests/test_cart.py:14: AssertionError"));
        assert!(!plain.excerpt.contains("cart = Cart()"), "source context is dropped");
        assert!(plain
            .excerpt
            .contains("where 1.0 = <bound method Cart.total of <shop.cart.Cart object>>()"));
        assert!(
            !plain.excerpt.contains("0x7f3c"),
            "object addresses change on every run"
        );

        let method = by_name(
            &parsed.failures,
            "tests/test_orders.py::TestCheckout::test_rejects_empty_cart",
        );
        assert_eq!(method.line, Some(21));
        assert_eq!(method.message, "assert 201 == 400");
        assert!(
            !method.excerpt.contains("created order 17"),
            "what a test printed is no part of its traceback"
        );

        // Two parameter sets of one test: two failures, each with its own traceback.
        let ten = by_name(&parsed.failures, "tests/test_orders.py::test_discount[10-90.0]");
        let fifty = by_name(&parsed.failures, "tests/test_orders.py::test_discount[50-50.0]");
        assert_eq!((ten.line, fifty.line), (Some(35), Some(35)));
        assert_eq!(
            (ten.message.as_str(), fifty.message.as_str()),
            ("KeyError: 10", "KeyError: 50")
        );
        assert!(ten.excerpt.contains("E       KeyError: 10") && ten.excerpt.contains("shop/pricing.py:8: KeyError"));
        assert!(fifty.excerpt.contains("E       KeyError: 50"));

        let setup = by_name(&parsed.failures, "tests/test_orders.py::test_list_orders");
        assert_eq!(setup.line, Some(52));
        assert_eq!(setup.message, "fixture 'db' not found");
    }

    #[test]
    fn short_tracebacks_and_quiet_tally() {
        let parsed = parse(FAIL_SHORT);
        assert_eq!(parsed.reported, Some(4));
        assert_eq!(parsed.summary.as_deref(), Some("4 failed, 4 passed"));
        assert_eq!(parsed.failures.len(), 4);
        let ten = by_name(&parsed.failures, "tests/test_orders.py::test_discount[10-90.0]");
        assert_eq!(ten.line, Some(35));
        assert_eq!(
            ten.excerpt,
            "tests/test_orders.py:35: in test_discount\n    assert apply_discount(100.0, percent) == expected\n\
             shop/pricing.py:8: in apply_discount\n    return price * (1 - percent / RATES[percent])\nE   KeyError: 10"
        );
        let method = by_name(
            &parsed.failures,
            "tests/test_orders.py::TestCheckout::test_rejects_empty_cart",
        );
        assert_eq!(method.line, Some(21));
        assert!(!method.excerpt.contains("created order"));
    }

    fn read(raw: &str) -> crate::ProxyFiltered {
        let opts = FilterOptions {
            keep_warnings: true,
            ..FilterOptions::default()
        };
        filter_for_proxy("pytest", raw, &opts)
    }

    #[test]
    fn what_a_failing_test_printed_is_shown_under_its_name() {
        let captured = "____________________ TestCheckout.test_rejects_empty_cart _____________________\n\
                        ----------------------------- Captured stdout call -----------------------------\n\
                        created order 17 with 0 items\n\
                        ------------------------------ Captured log call -------------------------------\n\
                        WARNING  shop.orders:orders.py:44 order 17 has no items\n";
        let got = read(FAIL_LONG);
        assert_eq!(got.others.join("\n") + "\n", captured);
        let text = got.with_others();
        let (_, printed) = captured.split_once('\n').unwrap();
        assert!(
            text.ends_with(&format!(
                "summary: 4 failed, 3 passed, 1 error\nalso printed:\n__ TestCheckout.test_rejects_empty_cart __\n{printed}"
            )),
            "{text}"
        );
        assert_eq!(read(PASS).others, Vec::<String>::new());
        assert_eq!(read(COLLECT).others, Vec::<String>::new());
    }

    #[test]
    fn of_many_printed_lines_the_errors_stay_under_the_name_of_their_test() {
        let mut raw =
            String::from("============================= test session starts ==============================\n");
        raw.push_str("=================================== FAILURES ===================================\n");
        for n in 0..20 {
            raw.push_str(&format!(
                "_________________________________ test_order_{n} _________________________________\n\
                 tests/test_orders.py:{n}: in test_order_{n}\n    assert 500 == 201\nE   assert 500 == 201\n\
                 ------------------------------ Captured log call -------------------------------\n\
                 INFO     shop.api:api.py:31 POST /orders/{n}, a line of some length that says little\n\
                 ERROR    shop.db:db.py:88 duplicate key value {n}\n\
                 INFO     shop.api:api.py:52 answered after 3 ms, another line that says little\n"
            ));
        }
        raw.push_str("============================== 20 failed in 0.40s ==============================\n");
        let text = read(&raw).with_others();
        for n in 0..20 {
            let title = text
                .find(&format!("\n__ test_order_{n} __\n"))
                .unwrap_or_else(|| panic!("{n}: {text}"));
            let error = text
                .find(&format!("ERROR    shop.db:db.py:88 duplicate key value {n}\n"))
                .unwrap();
            let next = text
                .find(&format!("\n__ test_order_{} __\n", n + 1))
                .unwrap_or(text.len());
            assert!(title < error && error < next, "{n}: {text}");
        }
    }

    #[test]
    fn a_line_that_starts_with_error_alone_is_not_pytest_s() {
        let rows: String = (0..40).map(|n| format!(" {n} | order {n}\n")).collect();
        let psql = format!(" id | name\n----+------\n{rows}(40 rows)\n\nERROR:  relation \"order_items\" does not exist\nLINE 1: select count(*) from order_items\n");
        let unittest: String = (0..4)
            .map(|n| {
                format!(
                    "======================================================================\n\
                     ERROR: test_tax_{n} (test_b.Orders)\n\
                     ----------------------------------------------------------------------\n\
                     Traceback (most recent call last):\n  File \"/srv/test_b.py\", line 7, in err\n    price(\"tax\")\nKeyError: 'tax'\n\n"
                )
            })
            .collect();
        for (tool, raw) in [
            ("psql", &psql),
            ("", &psql),
            ("python3", &unittest),
            ("make", &unittest),
        ] {
            let got = filter_for_proxy(tool, raw, &FilterOptions::default());
            assert!(!got.recognised && got.failures.is_empty(), "{tool}: {}", got.text);
        }
        // Beside a run of pytest its tests are none of pytest's failures either, whether or not
        // they say what they are for. All are shown with what went wrong.
        let described = unittest.replace("(test_b.Orders)\n", "(test_b.Orders)\nThe tax of an order.\n");
        for unittest in [unittest, described] {
            let many: String = (0..3).map(|n| unittest.replace("tax_", &format!("tax_{n}"))).collect();
            let got = read(&(many + PASS));
            assert!(got.failures.is_empty(), "{}", got.text);
            let text = got.with_others();
            assert_eq!(text.matches("ERROR: test_tax_").count(), 12, "{text}");
            assert_eq!(text.matches("KeyError: 'tax'\n").count(), 12, "{text}");
        }
        // A command that names pytest gets what pytest says of its own command line.
        let got = read("ERROR: file or directory not found: tests/gone.py\n\n");
        assert_eq!(got.failures.len(), 1);
    }

    #[test]
    fn a_failed_doctest_is_one_failure_with_what_came() {
        let raw = "============================= test session starts ==============================\n\
                   shop/cart.py F                                                           [  0%]\n\
                   =================================== FAILURES ===================================\n\
                   ___________________________ [doctest] shop.cart.total ___________________________\n\
                   001 The total of a cart.\n002 \n003 >>> total([])\n004 >>> total([1, 2])\n\
                   Expected:\n    4.0\nGot:\n    3.0\n\n/home/dev/shop/shop/cart.py:4: DocTestFailure\n\
                   =========================== short test summary info ============================\n\
                   FAILED shop/cart.py::shop.cart.total\n\
                   ======================== 1 failed, 211 passed in 1.31s =========================\n";
        let got = read(raw);
        assert_eq!(got.failures.len(), 1, "{}", got.text);
        let failed = &got.failures[0];
        assert_eq!(
            (failed.name.as_str(), failed.line),
            ("shop/cart.py::shop.cart.total", Some(4))
        );
        assert!(
            failed.excerpt.contains("Expected:\n    4.0\nGot:\n    3.0"),
            "{}",
            failed.excerpt
        );
        assert_eq!(got.others, Vec::<String>::new());

        // `--doctest-continue-on-failure`: every example that failed, each at its place.
        let one = |n: usize| {
            let text: String = (0..=n).map(|k| format!("{:03} >>> total([{k}])\n", k + 2)).collect();
            format!("001 The total of a cart.\n{text}Expected:\n    {n}.0\nGot:\n    {n}.5\n\n/home/dev/shop/shop/cart.py:{}: DocTestFailure\n", n + 2)
        };
        let (head, rest) = raw.split_once("001 The total").unwrap();
        let (_, tail) = rest.split_once("DocTestFailure\n").unwrap();
        let all: String = (0..6).map(one).collect();
        let got = read(&format!("{head}{all}{tail}"));
        assert_eq!(got.failures.len(), 1, "{}", got.text);
        let excerpt = &got.failures[0].excerpt;
        for n in 0..6 {
            let own = format!(
                ">>> total([{n}])\nExpected:\n    {n}.0\nGot:\n    {n}.5\n/home/dev/shop/shop/cart.py:{}: DocTestFailure",
                n + 2
            );
            assert!(excerpt.contains(&own), "{n}: {excerpt}");
        }
        assert_eq!(excerpt.lines().count(), 36, "{excerpt}");
    }

    #[test]
    fn subtests_are_counted_and_their_marks_are_progress() {
        let raw = "============================= test session starts ==============================\n\
                   collected 200 items\n\n\
                   tests/test_a1.py ,,,,.,,,-.                                              [ 50%]\n\
                   tests/test_a2.py ,,,,.,,,,.                                              [100%]\n\
                   ================= 200 passed, 800 subtests passed in 12.31s ==================\n";
        let got = read(raw);
        assert_eq!(got.with_others(), "ok: 200 passed, 800 subtests passed");
        // A subtest that failed is a failure, whatever the tests say.
        let failed = parse(&raw.replace("800 subtests passed", "2 subtests failed"));
        assert_eq!(failed.reported, Some(2));
        // Only a line of marks is one.
        assert!(!PROGRESS.is_match("--") && !PROGRESS.is_match("u,") && !PROGRESS.is_match("a-b.py -x"));
    }

    #[test]
    fn many_warnings_without_blank_lines_are_read_once() {
        let mut raw =
            String::from("=============================== warnings summary ===============================\n");
        for n in 0..20_000 {
            raw.push_str(&format!("  /x/a.py:{n}: DeprecationWarning: use b\n"));
        }
        raw.push_str("-- Docs: https://docs.pytest.org\n1 passed, 20000 warnings in 0.10s\n");
        let begun = std::time::Instant::now();
        let parsed = parse(&raw);
        assert_eq!(parsed.warnings.len(), 20_000);
        assert!(parsed.read.iter().all(|read| *read));
        // Reading every paragraph again for each of its lines took a hundred times as long.
        assert!(begun.elapsed().as_secs() < 3, "{:?}", begun.elapsed());
    }

    #[test]
    fn a_run_that_stopped_early_says_so() {
        let raw = "============================= test session starts ==============================\n\
                   collected 40 items\n\ntests/test_a.py ..F\n\n\
                   =================================== FAILURES ===================================\n\
                   ____________________________________ test_c ____________________________________\n\
                   tests/test_a.py:5: in test_c\n    assert 1 == 2\nE   assert 1 == 2\n\
                   =========================== short test summary info ============================\n\
                   FAILED tests/test_a.py::test_c - assert 1 == 2\n\
                   !!!!!!!!!!!!!!!!!!!!!!!!!! stopping after 1 failures !!!!!!!!!!!!!!!!!!!!!!!!!!!\n\
                   ========================= 1 failed, 2 passed in 0.02s ==========================\n";
        let got = read(raw);
        assert!(
            got.text
                .ends_with("summary: 1 failed, 2 passed; stopping after 1 failures\n"),
            "{}",
            got.text
        );
        assert_eq!(got.others, Vec::<String>::new());

        // Ctrl-C after two passes: not a pass, whatever the tally says.
        let raw = "============================= test session starts ==============================\n\
                   collected 3 items\n\ntests/test_a.py ..\n\n\
                   !!!!!!!!!!!!!!!!!!!!!!!!!!!!!! KeyboardInterrupt !!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!\n\
                   /home/dev/shop/tests/test_a.py:9: KeyboardInterrupt\n\
                   (to show a full traceback on KeyboardInterrupt use --full-trace)\n\
                   ============================== 2 passed in 0.31s ===============================\n";
        let got = read(raw);
        assert!(got.unparsed > 0, "{got:?}");
        assert!(got.others[0].ends_with("test_a.py:9: KeyboardInterrupt"), "{got:?}");
    }

    #[test]
    fn warnings_and_the_reasons_of_skipped_tests_are_kept() {
        let raw = "============================= test session starts ==============================\n\
                   platform linux -- Python 3.12.1, pytest-8.2.2, pluggy-1.5.0\nrootdir: /home/dev/shop\ncollected 4 items\n\n\
                   tests/test_a.py::test_one PASSED                                         [ 25%]\n\
                   tests/test_a.py::test_two SKIPPED (needs redis)                          [ 50%]\n\
                   tests/test_a.py::test_three PASSED                                       [ 75%]\n\
                   tests/test_a.py::test_four PASSED                                        [100%]\n\n\
                   =============================== warnings summary ===============================\n\
                   tests/test_a.py::test_one\ntests/test_a.py::test_three\n\
                   \x20 /home/dev/shop/shop/orders.py:12: DeprecationWarning: datetime.utcnow() is deprecated\n\
                   \x20   created = datetime.utcnow()\n\n\
                   tests/test_a.py::test_four\n\
                   \x20 /home/dev/shop/shop/db.py:7: DeprecationWarning: use connect() instead\n\
                   \x20   return open_db()\n\n\
                   -- Docs: https://docs.pytest.org/en/stable/how-to/capture-warnings.html\n\
                   =================== 3 passed, 1 skipped, 3 warnings in 0.12s ===================\n";
        let got = read(raw);
        assert_eq!(
            got.with_others(),
            "ok: 3 passed, 1 skipped, 3 warnings\nwarnings: 2 (2 rules)\n\
             DeprecationWarning: datetime.utcnow() is deprecated (1)\n  at shop/orders.py:12\n\
             DeprecationWarning: use connect() instead (1)\n  at shop/db.py:7\n\
             also printed:\ntests/test_a.py::test_two SKIPPED (needs redis)                          [ 50%]\n"
        );
        // A run that failed for another reason did not fail because of its warnings.
        let failed = FilterOptions {
            passed: Some(false),
            keep_warnings: true,
            ..FilterOptions::default()
        };
        let got = filter_for_proxy(
            "pytest",
            &format!("{raw}ERROR: Coverage failure: total of 71 is less than fail-under=80\n"),
            &failed,
        );
        assert!(got.text.contains("Coverage failure"), "{}", got.text);
        assert!(got.failures.iter().all(|f| f.name != "warning"), "{}", got.text);
    }

    #[test]
    fn another_section_is_shown() {
        let raw = "...                                                                      [100%]\n\
                   ================================ tests coverage ================================\n\
                   _______________ coverage: platform linux, python 3.12.1-final-0 ________________\n\n\
                   Name             Stmts   Miss  Cover\n------------------------------------\n\
                   shop/orders.py      40      9    78%\n------------------------------------\n\
                   TOTAL               40      9    78%\n3 passed in 0.12s\n";
        let got = read(raw);
        assert!(got.others.iter().any(|l| l.starts_with("shop/orders.py")), "{got:?}");
        assert!(got.others.iter().any(|l| l.contains("tests coverage")), "{got:?}");
        assert!(!got.others.iter().any(|l| l.starts_with("...")), "{got:?}");
    }

    #[test]
    fn collection_errors_are_failures() {
        let (failures, text) = filter_output("pytest", COLLECT);
        assert_eq!(failures.len(), 2);
        let import = by_name(&failures, "tests/test_orders.py");
        assert_eq!(import.file, "tests/test_orders.py");
        assert_eq!(import.line, Some(3));
        assert!(import
            .message
            .starts_with("ImportError: cannot import name 'create_order'"));
        // No message in the summary line: it comes from the traceback, and so does the line.
        let syntax = by_name(&failures, "tests/test_cart.py");
        assert_eq!(syntax.line, Some(9));
        assert_eq!(syntax.message, "SyntaxError: '(' was never closed");
        // Ten frames inside pytest and importlib are dropped; the error itself stays.
        assert_eq!(
            syntax.excerpt,
            "E     File \"/home/dev/shop/tests/test_cart.py\", line 9\nE       def test_total_rounds(\nE                            ^\nE   SyntaxError: '(' was never closed"
        );
        assert_eq!(
            import.excerpt,
            "tests/test_orders.py:3: in <module>\n    from shop.orders import create_order\nE   ImportError: cannot import name 'create_order' from 'shop.orders' (/home/dev/shop/shop/orders.py)"
        );
        assert!(text.ends_with("summary: 2 errors; Interrupted: 2 errors during collection\n"));
    }

    #[test]
    fn tracebacks_without_a_summary_block_still_name_the_tests() {
        let cut = FAIL_LONG
            .split("=========================== short test summary info")
            .next()
            .unwrap();
        let parsed = parse(cut);
        let mut names: Vec<&str> = parsed.failures.iter().map(|f| f.name.as_str()).collect();
        names.sort();
        assert_eq!(
            names,
            [
                "tests/test_cart.py::test_total_rounds",
                "tests/test_orders.py::TestCheckout::test_rejects_empty_cart",
                "tests/test_orders.py::test_discount[10-90.0]",
                "tests/test_orders.py::test_discount[50-50.0]",
                "tests/test_orders.py::test_list_orders",
            ]
        );
        assert_eq!(
            by_name(&parsed.failures, "tests/test_cart.py::test_total_rounds").line,
            Some(14)
        );
    }

    #[test]
    fn verbose_progress_lines_are_the_last_resort() {
        let raw = "============================= test session starts ==============================\n\
                   collected 3 items\n\n\
                   tests/test_cart.py::test_starts_empty PASSED                             [ 33%]\n\
                   tests/test_cart.py::test_total_rounds FAILED                             [ 66%]\n\
                   tests/test_cart.py::TestCart::test_add[a b] FAILED                       [100%]\n\n\
                   ========================= 2 failed, 1 passed in 0.02s ==========================\n";
        let parsed = parse(raw);
        let names: Vec<&str> = parsed.failures.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "tests/test_cart.py::test_total_rounds",
                "tests/test_cart.py::TestCart::test_add[a b]"
            ]
        );
        assert_eq!(parsed.failures[0].file, "tests/test_cart.py");
    }

    #[test]
    fn same_test_name_in_two_files_keeps_its_own_traceback() {
        let raw = "=================================== FAILURES ===================================\n\
                   __________________________________ test_total __________________________________\n\
                   tests/test_a.py:5: in test_total\n    assert total() == 1\nE   assert 2 == 1\n\
                   __________________________________ test_total __________________________________\n\
                   tests/test_b.py:9: in test_total\n    assert total() == 3\nE   assert 2 == 3\n\
                   =========================== short test summary info ============================\n\
                   FAILED tests/test_b.py::test_total - assert 2 == 3\n\
                   FAILED tests/test_a.py::test_total - assert 2 == 1\n\
                   2 failed in 0.01s\n";
        let parsed = parse(raw);
        assert_eq!(by_name(&parsed.failures, "tests/test_a.py::test_total").line, Some(5));
        assert_eq!(by_name(&parsed.failures, "tests/test_b.py::test_total").line, Some(9));
    }

    #[test]
    fn frames_inside_dependencies_are_dropped() {
        let raw = "=================================== FAILURES ===================================\n\
                   ________________________________ test_get_order ________________________________\n\n\
                   client = <FlaskClient <Flask 'shop'>>\n\n    def test_get_order(client):\n\
                   >       resp = client.get(\"/orders/1\")\n\ntests/test_orders.py:12: \n\
                   _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ \n\
                   .venv/lib/python3.11/site-packages/werkzeug/test.py:1160: in get\n    return self.open(*args, **kw)\n\
                   .venv/lib/python3.11/site-packages/flask/app.py:882: in full_dispatch_request\n    rv = self.dispatch_request()\n\
                   shop/routes.py:21: in get_order\n    return jsonify(repo.load(order_id))\n\
                   _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ \n\n\
                   order_id = 1\n\n    def load(order_id):\n>       return ORDERS[order_id]\nE       KeyError: 1\n\n\
                   shop/repo.py:9: KeyError\n\
                   _______________________________ test_fetch_rates _______________________________\n\n\
                   >       rates = fetch()\n\ntests/test_rates.py:7: \n\
                   _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ _ \n\n\
                   >       raise ConnectionError(e, request=request)\n\
                   E       requests.exceptions.ConnectionError: connection refused\n\n\
                   /usr/lib/python3/dist-packages/requests/adapters.py:519: ConnectionError\n\
                   =========================== short test summary info ============================\n\
                   FAILED tests/test_orders.py::test_get_order - KeyError: 1\n\
                   FAILED tests/test_rates.py::test_fetch_rates - requests.exceptions.ConnectionError: connection refused\n\
                   ============================== 2 failed in 0.21s ===============================\n";
        let parsed = parse(raw);
        let order = by_name(&parsed.failures, "tests/test_orders.py::test_get_order");
        assert_eq!(order.line, Some(12));
        assert_eq!(
            order.excerpt,
            ">       resp = client.get(\"/orders/1\")\ntests/test_orders.py:12:\n\
             shop/routes.py:21: in get_order\n    return jsonify(repo.load(order_id))\n\
             >       return ORDERS[order_id]\nE       KeyError: 1\nshop/repo.py:9: KeyError"
        );
        // The error was raised inside a dependency: its statement goes, the error stays.
        let rates = by_name(&parsed.failures, "tests/test_rates.py::test_fetch_rates");
        assert_eq!(rates.line, Some(7));
        assert_eq!(
            rates.excerpt,
            ">       rates = fetch()\ntests/test_rates.py:7:\nE       requests.exceptions.ConnectionError: connection refused"
        );
    }

    #[test]
    fn usage_error_keeps_the_explanation() {
        let (failures, text) = filter_output("pytest", USAGE_ERROR);
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].name, "pytest");
        assert!(text.contains("pytest: error: unrecognized arguments: --cov=shop"));
    }

    #[test]
    fn internal_error_is_reported_even_though_the_tally_looks_calm() {
        let (failures, text) = filter_output("pytest", INTERNAL_ERROR);
        assert_eq!(failures.len(), 1);
        assert_eq!(failures[0].name, "INTERNALERROR");
        assert_eq!(
            failures[0].message,
            "AttributeError: 'Function' object has no attribute 'priority'"
        );
        assert!(text.contains("File \"/home/dev/shop/conftest.py\", line 12, in pytest_collection_modifyitems"));
    }

    #[test]
    fn parameter_ids_with_the_separator_keep_their_node_id() {
        let raw = "=================================== FAILURES ===================================\r\n\
                   ______________________________ test_x[a - b] _______________________________\r\n\
                   tests/test_a.py:5: in test_x\r\n    assert 1 == 2\r\nE   assert 1 == 2\r\n\
                   ____________________ TestA.test_w[http://x/y?a=1 - 2] _____________________\r\n\
                   tests/my dir/test_b.py:12: in test_w\r\n    assert 0\r\nE   assert 0\r\n\
                   =========================== short test summary info ============================\r\n\
                   FAILED tests/test_a.py::test_x[a - b] - assert 1 == 2\r\n\
                   FAILED tests/my dir/test_b.py::TestA::test_w[http://x/y?a=1 - 2] - assert 0\r\n\
                   FAILED tests/test_a.py::test_y[x y] - AssertionError: boom - bang [1]\r\n\
                   FAILED tests/test_a.py::test_z[a - b]\r\n\
                   FAILED tests/test_a.py::test_v[[ - x] - boom\r\n\
                   FAILED tests/test_a.py::test_plain - assert [1] - [2] == 0\r\n\
                   ERROR tests/test_c.py - ImportError: no module [x] - y\r\n\
                   ======================== 6 failed, 1 error in 0.01s =========================\r\n";
        let (failures, text) = filter_output("pytest", raw);
        let mut got: Vec<(&str, Option<u32>, &str)> = failures
            .iter()
            .map(|f| (f.name.as_str(), f.line, f.message.as_str()))
            .collect();
        got.sort();
        assert_eq!(
            got,
            [
                (
                    "tests/my dir/test_b.py::TestA::test_w[http://x/y?a=1 - 2]",
                    Some(12),
                    "assert 0"
                ),
                ("tests/test_a.py::test_plain", None, "assert [1] - [2] == 0"),
                ("tests/test_a.py::test_v[[ - x]", None, "boom"),
                ("tests/test_a.py::test_x[a - b]", Some(5), "assert 1 == 2"),
                ("tests/test_a.py::test_y[x y]", None, "AssertionError: boom - bang [1]"),
                ("tests/test_a.py::test_z[a - b]", None, ""),
                ("tests/test_c.py", None, "ImportError: no module [x] - y"),
            ]
        );
        assert_eq!(
            by_name(&failures, "tests/test_a.py::test_x[a - b]").file,
            "tests/test_a.py"
        );
        assert!(!text.contains("unparsed output"), "{text}");
    }

    #[test]
    fn split_entry_prefers_the_id_a_traceback_block_has() {
        fn split_entry<'a>(rest: &'a str, titles: &[&str]) -> (&'a str, Option<&'a str>) {
            super::split_entry(rest, &known(titles.iter().copied()))
        }
        assert_eq!(
            split_entry("a.py::t[x] - y] - boom", &[]),
            ("a.py::t[x]", Some("y] - boom"))
        );
        assert_eq!(
            split_entry("a.py::t[x] - y] - boom", &["t[x] - y]"]),
            ("a.py::t[x] - y]", Some("boom"))
        );
        assert_eq!(
            split_entry("a.py::C::t[x] - y]", &["ERROR at setup of C.t[x] - y]"]),
            ("a.py::C::t[x] - y]", None)
        );
        assert_eq!(split_entry("a.py::t[x] - y]", &[]), ("a.py::t[x]", Some("y]")));
        assert_eq!(split_entry("a.py::t", &[]), ("a.py::t", None));
        assert_eq!(
            split_entry("dir[1]/a.py::t - boom", &[]),
            ("dir[1]/a.py::t", Some("boom"))
        );
    }

    #[test]
    fn titles_and_node_ids_convert_both_ways() {
        assert_eq!(
            block_title("TestA::TestB::test_x[a::b-1.5]"),
            "TestA.TestB.test_x[a::b-1.5]"
        );
        assert_eq!(node_tail("TestA.test_x[1.5]"), "TestA::test_x[1.5]");
        assert_eq!(node_tail("ERROR at setup of test_x"), "test_x");
        assert!(same_file("/home/dev/shop/tests/test_a.py", "tests/test_a.py"));
        assert!(!same_file("tests/other_test_a.py", "test_a.py"));
        assert_eq!(
            strip_root("/home/dev/shop/tests/a.py", Some("/home/dev/shop")),
            "tests/a.py"
        );
        assert_eq!(
            strip_root("/home/dev/shopping/a.py", Some("/home/dev/shop")),
            "/home/dev/shopping/a.py"
        );
        assert_eq!(strip_root("tests/a.py", None), "tests/a.py");
    }
}
