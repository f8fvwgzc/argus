//! What each kind of output becomes.
//!
//! A filter is a pure function from the text a command printed to a shorter
//! one, and a few words on what is missing from it. It returns `None` when the
//! text does not read as what it expects: then the output stays as it is. No
//! failure, error or warning that a tool lists is left out; in a log, equal
//! ones are told once, with how many there were.

pub mod git;
pub mod listing;
pub mod logs;

use crate::family::{basename, Family};
use argus_proxy::command::normalise;
use argus_proxy::lockfile::lockfile_summary;
use argus_proxy::shorten::{
    cap_search_parts, check_parts, clip_match_lines, inert, looked_for, minify_json, terminal_only, with_odd_ones,
    CheckDecision, RunStatus,
};
use argus_proxy::{long, noise, wrapped};
use argus_retrieve::budget::count;
use regex::Regex;
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;

pub use argus_proxy::wrapped::CODEX_CUT;

/// An output of fewer tokens is never touched.
const MIN_TOKENS: usize = 200;
/// A shortened output, with its closing line, is at most this share of the whole.
const MAX_SHARE: f64 = 0.7;
/// An output of fewer bytes cannot have [`MIN_TOKENS`] worth saving. It is
/// printed without loading the token counter, which takes a moment.
const MIN_BYTES: usize = 600;

/// A shortened output.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Short {
    /// The text to print, without the closing line.
    pub text: String,
    /// What was done, for the closing line: `one line per commit`.
    pub what: String,
}

impl Short {
    fn new(text: impl Into<String>, what: impl Into<String>) -> Short {
        Short {
            text: text.into(),
            what: what.into(),
        }
    }
}

/// How the command ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ended {
    /// Its exit code; `None` when a signal ended it.
    pub exit: Option<i32>,
    /// It ran inside a script of Codex's, which prints the output as it is.
    /// The proxy cannot tell such an output's command, so what it would do
    /// (put the task's files first in a long search) is done here.
    pub nested: bool,
}

impl Ended {
    fn failed(self) -> bool {
        self.exit.is_some_and(|code| code != 0)
    }

    /// The same for the readers of a check's output.
    fn status(self) -> RunStatus {
        RunStatus {
            exit: self.exit,
            running: false,
            // Ended by a signal: what was printed is not all of it, never a pass.
            masked: self.exit.is_none(),
        }
    }
}

/// Whether a command runs other programs. Its output may then have one in it
/// that RTK or Argus shortened; of the others the text only speaks of such.
fn runs_others(family: &Family) -> bool {
    matches!(
        family,
        Family::Check(_) | Family::Runner | Family::Progress | Family::RunLog
    )
}

/// What Apple's `git`, `make`, `python3` and the like may say in a sandbox
/// before they start: that they cannot write a file about where the tools are.
/// None of these lines is about the command.
static NOTES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"^(?:[A-Za-z][\w.+-]*: (?:warning: confstr\(\) failed with code -?\d+: couldn't get path of DARWIN_USER_TEMP_DIR; using /tmp instead",
        r"|error: couldn't [a-z ]+ cache file '[^']*/xcrun_db[^']*'.*)",
        r"|\d{4}-\d{2}-\d{2} \d{2}:\d{2}:\d{2}\.\d+ xcodebuild\[\d+:\d+\] .*\bDVT(?:FilePathFSEvents|DeveloperPaths): .*)$",
    ))
    .expect("the pattern is a valid regex")
});

/// So many of them `git` says itself.
const NOTES_OF_ONE: usize = 8;

/// The text without the first [`NOTES`] in front of it, `most` at most, and,
/// with `all`, without those between its lines; and how many they were.
fn without_notes(text: &str, most: usize, all: bool) -> (Cow<'_, str>, usize) {
    let is_note = |line: &&str| NOTES.is_match(line.trim_end());
    let first: Vec<&str> = text.split_inclusive('\n').take(most).take_while(is_note).collect();
    let rest = &text[first.iter().map(|l| l.len()).sum()..];
    let mut notes = first.len();
    let more = ["DARWIN_USER_", "/xcrun_db", "DVTFilePathFSEvents"];
    if !all || !more.iter().any(|m| rest.contains(m)) {
        return (rest.into(), notes);
    }
    let kept = rest.split_inclusive('\n').filter(|line| {
        let note = is_note(line);
        notes += usize::from(note);
        !note
    });
    let kept: String = kept.collect();
    (kept.into(), notes)
}

/// The shorter form of what a command printed, when it has one.
pub fn shorten(family: &Family, words: &[String], text: &str, ended: Ended) -> Option<Short> {
    if text.len() < MIN_BYTES || (runs_others(family) && argus_proxy::shorten::condensed_upstream(text)) {
        return None;
    }
    if let Some(short) = unread(family, words, text, ended) {
        return Some(short);
    }
    let program = words.first().map_or("", |w| basename(w));
    let (text, notes) = match family {
        // What a log or a file has in it is what was asked for.
        Family::Logs | Family::RunLog => (text.into(), 0),
        Family::Search(_) if program != "git" => (text.into(), 0),
        Family::Search(_) => without_notes(text, NOTES_OF_ONE, false),
        // The lines of a patch are named by their place in the whole output.
        Family::Patch | Family::GitLog => without_notes(text, usize::MAX, false),
        _ => without_notes(text, usize::MAX, true),
    };
    let short = by_family(family, words, &text, notes, ended);
    let left_out = match notes {
        0 => return short,
        1 => "a macOS line about a cache file left out".to_string(),
        n => format!("{n} macOS lines about a cache file left out"),
    };
    Some(match short {
        Some(short) => Short::new(short.text, format!("{}; {left_out}", short.what)),
        None => Short::new(text, left_out),
    })
}

/// [`shorten`] for a text that had `before` lines more in front.
fn by_family(family: &Family, words: &[String], text: &str, before: usize, ended: Ended) -> Option<Short> {
    // Patches, JSON and lock files are read byte by byte; the rest as a
    // terminal would show it, with repeated lines counted. Those of a log and
    // of a commit's message are counted by their filters.
    let (cleaned, how) = match family {
        Family::Patch | Family::Json | Family::Lockfile(_) => (None, ""),
        Family::GitLog | Family::Logs | Family::RunLog => (terminal_only(text), "as a terminal shows it"),
        _ => (inert(text), "as a terminal shows it, repeated lines counted"),
    };
    let clean = cleaned.as_deref().unwrap_or(text);
    let short = match family {
        Family::Check(tool) => check(tool, words, clean, ended),
        Family::Runner => check("", words, clean, ended),
        Family::GitLog => git::log(clean).or_else(|| git::patch(clean, before)),
        Family::GitStatus => git::status(clean),
        Family::Patch => git::patch(clean, before).or_else(|| git::stat(clean)),
        Family::Search(args) => {
            // The proxy knows which files the task is about, and puts those
            // first. It can do that for a search Codex ran itself, unless
            // Codex cuts the output before the proxy sees it.
            if !ended.nested && count(clean) < CODEX_CUT {
                return None;
            }
            let clipped = clip_match_lines(clean, args);
            let lines = clipped.as_deref().unwrap_or(clean);
            match cap_search_parts(lines, &|_| false, looked_for(lines, args).as_ref()) {
                Some((text, closing)) => Some(Short::new(text, closing)),
                None => clipped.map(|text| Short::new(text, "very long lines clipped")),
            }
        }
        Family::Listing { dates } => listing::long(clean, *dates).or_else(|| listing::recursive(clean)),
        Family::Paths => listing::paths(clean),
        Family::Tree => listing::tree(clean),
        Family::Processes { sorted } => listing::processes(clean, *sorted),
        Family::Logs => log(logs::similar(clean), words, text),
        Family::RunLog => log(logs::run_log(clean), words, text),
        Family::Json => minify_json(text).map(|t| {
            let more = if fits(&t, CODEX_CUT) {
                ""
            } else {
                ", still longer than Codex shows"
            };
            Short::new(t, format!("JSON without the spaces between its parts{more}"))
        }),
        Family::Lockfile(path) => {
            let summary = lockfile_summary(path, text)?;
            // Its first line says what the list is; the closing line says it too.
            let (_, list) = summary.split_once('\n')?;
            Some(Short::new(
                list,
                format!("package list of {path}: name@version, sorted"),
            ))
        }
        Family::Progress => progress(words, clean, ended),
    };
    // Codex would cut the middle out of a long one. The proxy cleans the others.
    short.or_else(|| {
        let cleaned = cleaned?;
        (text.len() > CODEX_CUT && count(text) > CODEX_CUT).then(|| Short::new(cleaned, how))
    })
}

/// A long output of a runner that no parser reads, cut as the proxy cuts one; and one of
/// a check that failed, too long for Codex, in which no parser finds what failed. The lines
/// left out are named by their numbers in the whole output.
fn unread(family: &Family, words: &[String], whole: &str, ended: Ended) -> Option<Short> {
    let tool = match family {
        Family::Check(tool) => tool,
        Family::Runner => "",
        _ => return None,
    };
    let said = long::Words::of_command(&crate::family::line(words));
    let cleaned = inert(whole);
    let clean = cleaned.as_deref().unwrap_or(whole);
    if said.secret || fits(clean, long::MIN_TOKENS) {
        return None;
    }
    let too_long = ended.failed() && !fits(clean, CODEX_CUT);
    let is_read = match check_parts(tool, clean, ended.status()) {
        Err(CheckDecision::NotACheck) if *family == Family::Runner => progress(words, clean, ended).is_some(),
        Err(_) if too_long => !failures(tool, clean).failures.is_empty(),
        _ => true,
    };
    if is_read {
        return None;
    }
    // Not surely what the run itself says, but more than its end alone.
    let any = || {
        let only_its_end = too_long && !argus_filter::has_errors_above_its_end(&failures(tool, clean).text);
        only_its_end.then(|| long::shorten(whole, None)).flatten()
    };
    let (text, what) = long::shorten(whole, Some(said)).or_else(any)?;
    Some(Short::new(text, what))
}

/// A log with few entries alike, as when each has an id of its own, is still long after they were
/// counted. Codex would cut its middle out, whatever is said there: it is cut as the proxy cuts a
/// long output, which keeps what went wrong. The lines left out are named by their numbers in `whole`.
fn log(counted: Option<Short>, words: &[String], whole: &str) -> Option<Short> {
    if fits(counted.as_ref().map_or(whole, |short| &short.text), CODEX_CUT) {
        return counted;
    }
    let said = long::Words::of_command(&crate::family::line(words));
    // It is known to be a log, also when its lines have neither a time nor a level.
    let cut = long::shorten(whole, Some(said)).or_else(|| long::shorten(whole, None));
    cut.map(|(text, what)| Short::new(text, what)).or(counted)
}

/// What a run that failed says of its failures, in about half of what Codex would show.
fn failures(tool: &str, text: &str) -> argus_filter::ProxyFiltered {
    let opts = argus_filter::FilterOptions {
        passed: Some(false),
        max_bytes: 2 * argus_filter::MAX_FILTERED_BYTES,
        keep_warnings: true,
    };
    argus_filter::filter_for_proxy(tool, text, &opts)
}

/// A run of a tool that checks or builds: its result, all the failures and
/// warnings it listed, and what it printed that no parser reads.
fn check(tool: &str, words: &[String], text: &str, ended: Ended) -> Option<Short> {
    match check_parts(tool, text, ended.status()) {
        Ok((result, warnings)) => {
            let listed = match warnings {
                0 => "",
                1 => ", its 1 warning included",
                _ => ", all its warnings included",
            };
            let failed = ended.exit != Some(0);
            let what = if failed {
                format!("the failures the tool listed{listed}, without what passed")
            } else {
                format!("the result{listed}, without the progress")
            };
            Some(Short::new(result, what))
        }
        Err(CheckDecision::NotACheck) if ended.exit == Some(0) => progress(words, text, ended),
        // Failed, and no parser can say all that did. Codex would cut a long
        // output in the middle; the failures that were read, the lines around
        // the errors and the end are the better part.
        Err(_) if ended.failed() && count(text) > CODEX_CUT => {
            let read = failures(tool, text);
            let (kept, what) = if !read.failures.is_empty() && !read.cut {
                let all = match tool {
                    "" => with_odd_ones(&read),
                    _ => read.with_others(),
                };
                (
                    all,
                    "the failures the tool listed, and of the rest the errors and the end",
                )
            } else if read.cut {
                (read.text, "some of the errors, the lines around them, and the end")
            } else if argus_filter::has_errors_above_its_end(text) {
                (read.text, "the lines around the errors, and the end")
            } else {
                (read.text, "the end")
            };
            Some(Short::new(kept, what))
        }
        Err(_) => None,
    }
}

/// An install, a transfer or a build that went well: without its progress lines.
fn progress(words: &[String], text: &str, ended: Ended) -> Option<Short> {
    if ended.exit != Some(0) {
        return None;
    }
    let n = normalise(&crate::family::line(words))?;
    let (kept, dropped) = noise::without_progress(&n, text)?;
    Some(Short::new(kept, format!("{dropped} progress lines left out")))
}

/// The output to print for a shortened one: its text and the closing line that
/// names the file with the whole output. `None` when that is not enough
/// shorter than the whole, which has `before` tokens.
pub fn closed(short: &Short, before: usize, file: Option<&str>) -> Option<String> {
    if before < MIN_TOKENS {
        return None;
    }
    let (out, shown) = wrapped::closed(&short.text, &short.what, before, file);
    (shown as f64 <= before as f64 * MAX_SHARE).then_some(out)
}

/// Whether `text` has at most `most` tokens. A very long one is not counted,
/// which would take a moment: hardly a token is longer than 40 bytes.
fn fits(text: &str, most: usize) -> bool {
    text.len() <= most.saturating_mul(40) && count(text) <= most
}

/// A folder or a name of a list whose parts have a blank between them.
fn in_list(name: &str) -> Cow<'_, str> {
    match name {
        "" => "./".into(),
        _ if name.contains(char::is_whitespace) => format!("\"{name}\"").into(),
        _ => name.into(),
    }
}

/// What [`by_folder`] left out of a list, in words.
#[derive(Debug, PartialEq, Eq)]
struct LeftOut {
    what: String,
    /// Some names are still there.
    some_names: bool,
}

/// Names under their folder, one line per folder: `src/ a.rs b.rs`. For a list
/// that is too long also so, only the first names of a folder, or only counts.
/// Lossless as long as `most` allows.
fn by_folder(files: &[(String, String)], most: usize) -> (String, Option<LeftOut>) {
    let mut folders: Vec<(&str, Vec<&str>)> = Vec::new();
    let mut places: HashMap<&str, usize> = HashMap::new();
    for (dir, name) in files {
        let place = *places.entry(dir).or_insert(folders.len());
        if place == folders.len() {
            folders.push((dir, Vec::new()));
        }
        folders[place].1.push(name);
    }
    let render = |names_shown: usize| {
        let mut out = String::new();
        for (dir, names) in &folders {
            out.push_str(&in_list(dir));
            for name in names.iter().take(names_shown) {
                out.push(' ');
                out.push_str(&in_list(name));
            }
            match names.len().saturating_sub(names_shown) {
                0 => {}
                more if names_shown == 0 => out.push_str(&format!(" {more} entries")),
                more => out.push_str(&format!(" +{more} more")),
            }
            out.push('\n');
        }
        out
    };
    let whole = render(usize::MAX);
    if fits(&whole, most) {
        return (whole, None);
    }
    for names_shown in [12, 5, 0] {
        let text = render(names_shown);
        if fits(&text, most) || (names_shown == 0 && folders.len() <= 40) {
            let what = match names_shown {
                0 => "only the number of entries in each folder".to_string(),
                n => format!("at most {n} names of each folder"),
            };
            let some_names = names_shown > 0;
            return (text, Some(LeftOut { what, some_names }));
        }
    }
    // Too many folders as well: those nearest the top, with everything below them counted.
    let mut depth = folders.iter().map(|(d, _)| parts(d)).max().unwrap_or(1);
    loop {
        depth = depth.saturating_sub(1).max(1);
        let mut top: Vec<(&str, usize)> = Vec::new();
        let mut places: HashMap<&str, usize> = HashMap::new();
        for (dir, names) in &folders {
            let cut = cut_at(dir, depth);
            let place = *places.entry(cut).or_insert(top.len());
            if place == top.len() {
                top.push((cut, 0));
            }
            top[place].1 += names.len();
        }
        let text: String = top
            .iter()
            .map(|(d, n)| format!("{} {n} entries\n", in_list(d)))
            .collect();
        if fits(&text, most) || depth == 1 {
            let mut lines: Vec<&str> = text.lines().collect();
            let all = lines.len();
            lines.truncate(200);
            let mut text = lines.join("\n") + "\n";
            if all > 200 {
                text.push_str(&format!("and {} more folders\n", all - 200));
            }
            let what = format!("only the number of entries below each folder, {depth} deep");
            let some_names = false;
            return (text, Some(LeftOut { what, some_names }));
        }
    }
}

/// How many folders deep `dir` is.
fn parts(dir: &str) -> usize {
    dir.split('/').filter(|p| !p.is_empty()).count()
}

/// The first `depth` folders of `dir`, with a `/` at the end.
fn cut_at(dir: &str, depth: usize) -> &str {
    let mut end = 0;
    let mut seen = 0;
    for part in dir.split_inclusive('/') {
        if !part.trim_end_matches('/').is_empty() {
            if seen == depth {
                break;
            }
            seen += 1;
        }
        end += part.len();
    }
    &dir[..end]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(paths: &[&str]) -> Vec<(String, String)> {
        paths
            .iter()
            .map(|p| {
                let at = p.rfind('/').map_or(0, |i| i + 1);
                (p[..at].to_string(), p[at..].to_string())
            })
            .collect()
    }

    const NOTES_OF_GIT: &str = "git: warning: confstr() failed with code 5: couldn't get path of DARWIN_USER_TEMP_DIR; using /tmp instead\n\
        git: error: couldn't create cache file '/tmp/xcrun_db-LnO1CJGY' (errno=Operation not permitted)\n\
        2026-12-23 00:58:06.890 xcodebuild[64310:212504263]  DVTFilePathFSEvents: Failed to start fs event stream.\n\
        2026-12-23 00:58:07.054 xcodebuild[64310:212504246] [MT] DVTDeveloperPaths: Failed to get length of DARWIN_USER_CACHE_DIR from confstr(3), error = Error Domain=NSPOSIXErrorDomain Code=5 \"Input/output error\". Using NSCachesDirectory instead.\n";

    fn shortened(command: &str, text: &str, exit: i32) -> Option<Short> {
        let words: Vec<String> = command.split(' ').map(str::to_string).collect();
        let family = crate::family::family(&words).unwrap_or_else(|| panic!("{command}"));
        let ended = Ended {
            exit: Some(exit),
            nested: false,
        };
        shorten(&family, &words, text, ended)
    }

    #[test]
    fn a_long_run_that_cannot_be_told_whole_names_what_failed() {
        // Failed tests of a tool that no parser knows, and a type error that
        // one reads.
        let node = |package: &str, failed: usize| -> String {
            let stack: String = (0..12)
                .map(|n| format!("      at TestContext.<anonymous> (file:///srv/shop/price.test.js:{n}:62)\n"))
                .collect();
            let failed: String = (0..failed)
                .map(|n| format!("✖ {package} price {n} with tax (0.41ms)\n  AssertionError [ERR_ASSERTION]: Expected values to be strictly equal:\n  \n  {n} !== 3\n  \n{stack}"))
                .collect();
            format!("\n> @shop/{package}@1.0.0 test\n> node --test\n\n{failed}")
        };
        let types = "\n> @shop/types@1.0.0 test\n> tsc -p .\n\nsrc/index.ts(3,7): error TS2322: Type 'string' is not assignable to type 'number'.\n";
        let named = |failed: usize| {
            let text = format!("{}{}{types}", node("api", failed), node("web", failed));
            assert!(count(&text) > CODEX_CUT);
            let short = shortened("npm test --workspaces", &text, 1).unwrap();
            for line in ["  0 !== 3\n", "TS2322"] {
                assert!(short.text.contains(line), "{line}: {}", short.text);
            }
            assert!(count(&short.text) < CODEX_CUT * 7 / 10, "{}", count(&short.text));
            let shown = ["api", "web"].map(|package| {
                (0..failed)
                    .filter(|n| short.text.contains(&format!("✖ {package} price {n} with")))
                    .count()
            });
            (short.what, shown)
        };
        assert_eq!(
            named(30),
            (
                "the failures the tool listed, and of the rest the errors and the end".into(),
                [30, 30]
            )
        );
        // More of them than there is room for.
        let (what, shown) = named(100);
        assert_eq!(what, "some of the errors, the lines around them, and the end");
        assert!(shown.iter().all(|n| *n > 30), "{shown:?}");

        // A tool's own list, and then a program that no parser knows.
        let pytest = "============================= test session starts ==============================\n\
            collected 2 items\n\n\
            tests/test_cart.py FF                                                    [100%]\n\n\
            =================================== FAILURES ===================================\n\
            __________________________________ test_total __________________________________\n\n\
            \u{20}   def test_total():\n>       assert total() == 3\nE       assert 2 == 3\n\ntests/test_cart.py:4: AssertionError\n\
            =========================== short test summary info ============================\n\
            FAILED tests/test_cart.py::test_total - assert 2 == 3\n\
            ============================== 1 failed, 1 passed in 0.02s ==============================\n";
        let steps: String = (0..2_000)
            .map(|n| format!("scenario {n}: pay by card in shop {n}\n"))
            .collect();
        let text = format!("{pytest}{steps}scenario 2000: pay by card FAILED, no receipt\n");
        assert!(count(&text) > CODEX_CUT);
        let short = shortened("make check", &text, 2).unwrap();
        assert_eq!(
            short.what,
            "the failures the tool listed, and of the rest the errors and the end"
        );
        for line in [
            "test_total",
            "assert 2 == 3",
            "scenario 2000: pay by card FAILED, no receipt",
        ] {
            assert!(short.text.contains(line), "{line}: {}", short.text);
        }
    }

    /// What a tool prints that no parser knows.
    fn packing() -> String {
        let steps = |n: std::ops::Range<usize>| -> String {
            n.map(|n| format!("[{n}/900] Packing panel_{n}.bin from {} parts\n", n % 17 + 2))
                .collect()
        };
        format!(
            "{}error: panel_412 does not fit: 3 parts are left over\n{}Packed 899 of 900 panels\n",
            steps(1..413),
            steps(413..901)
        )
    }

    #[test]
    fn a_long_run_that_nobody_reads_keeps_its_start_its_end_and_its_errors() {
        let text = packing();
        // Also with lines of macOS in front: the numbers are those of the whole output.
        for whole in [
            text.clone(),
            format!("{}{text}", NOTES_OF_GIT.replace("git: ", "make: ")),
        ] {
            for (command, exit) in [("make check", 0), ("make check", 2), ("npm test", 1)] {
                let short = shortened(command, &whole, exit).unwrap();
                assert_eq!(
                    short.what,
                    "the first and the last lines of a long output, and those in between that look like an error, a warning or a total, or are unlike the rest"
                );
                assert!(count(&short.text) < 2_700, "{}", count(&short.text));
                assert!(short.text.starts_with(&whole[..200]), "{}", short.text);
                assert!(short
                    .text
                    .ends_with("[900/900] Packing panel_900.bin from 18 parts\nPacked 899 of 900 panels\n"));
                let before_the_error = |text: &str| -> Vec<String> {
                    let before = text
                        .lines()
                        .take_while(|line| !line.starts_with("error: panel_412 does not fit"));
                    before.map(str::to_string).collect()
                };
                // The start, and then the one line for the gap.
                let (shown, last) = (before_the_error(&short.text), before_the_error(&whole).len());
                let start = shown.len() - 1;
                assert_eq!(
                    shown[start],
                    format!("argus: lines {}-{last} left out ({} lines)", start + 1, last - start)
                );
                assert!(closed(&short, count(&whole), Some("/tmp/argus-501/3f2a9c1b04.txt")).is_some());
            }
        }
        // One that names a secret stays as it was, and so does what a runner was asked to show.
        assert_eq!(shortened("npm test -- --token=x", &text, 0), None);
        let source: String = (0..400)
            .map(|n| format!("pub fn settle_{n}(order: &Order) -> Money {{\n    order.lines[{n}].price\n}}\n\n"))
            .collect();
        assert_eq!(shortened("make check", &source, 0), None);
        // A parser that reads it comes first.
        let passed: String = (0..700)
            .map(|n| format!("tests/test_orders.py::test_case_number_{n} PASSED [{:3}%]\n", n / 7))
            .collect();
        let run = format!("============================= test session starts ==============================\ncollected 700 items\n\n{passed}\n============================= 700 passed in 9.87s ==============================\n");
        let short = shortened("make check", &run, 0).unwrap();
        assert_eq!(short.what, "the result, without the progress");
    }

    #[test]
    fn a_long_log_with_an_id_in_every_line_keeps_its_errors() {
        // An id of letters and digits is no number that varies: no two lines are alike.
        let id = |n: usize| format!("{:x}", n * 7_919 + 0xabcde);
        let error = "ERROR worker-3 cannot reach the payment service: connection refused (attempt 4)";
        let line = |n: usize| match n {
            1_500 => error.to_string(),
            _ => format!(
                "INFO  worker-{} handled job {} of customer {}",
                n % 7,
                id(n),
                id(n * 31)
            ),
        };
        let time = |n: usize| format!("2026-12-25T09:{:02}:{:02}Z ", n / 60 % 60, n % 60);
        let logged = |n: usize| format!("{}{}\n", time(n), line(n));
        let plain = |n: usize| format!("{}\n", line(n));
        let of_a_run = |n: usize| {
            format!(
                "test\tRun make check\t{}{}\n",
                time(n).replace("Z ", ".1234567Z "),
                line(n)
            )
        };
        let kinds: [(&str, &dyn Fn(usize) -> String); 4] = [
            ("docker logs web", &logged),
            ("kubectl logs web-0", &plain),
            ("journalctl -u web", &logged),
            ("gh run view 12 --log", &of_a_run),
        ];
        for (command, line) in kinds {
            let text: String = (0..3_000).map(line).collect();
            assert!(count(&text) > CODEX_CUT);
            let short = shortened(command, &text, 0).unwrap();
            assert!(short.text.contains(error), "{command}: {}", short.text);
            assert!(
                short.text.starts_with(&line(0)) && short.text.ends_with(&line(2_999)),
                "{command}"
            );
            assert!(
                short.text.contains("argus: lines ") && count(&short.text) < 2_700,
                "{command}"
            );
            assert!(closed(&short, count(&text), Some("/tmp/argus-501/3f2a9c1b04.txt")).is_some());
        }
        // What Codex shows whole is left to the proxy.
        let few: String = (0..200).map(logged).collect();
        assert_eq!(shortened("docker logs web", &few, 0), None);
        // Of entries that are alike some are shown, and the others counted.
        let alike: String = (0..3_000)
            .map(|n| format!("{}GET /orders/{n} 200\n", time(n)))
            .collect();
        assert!(shortened("docker logs web", &alike, 0)
            .unwrap()
            .what
            .contains("repeat others"));
    }

    #[test]
    fn a_failure_of_another_kind_is_shown_beside_the_one_a_parser_reads() {
        let tsc = "src/app.ts(41,9): error TS2322: Type 'string' is not assignable to type 'number'.\n";
        let rustc = "error[E0425]: cannot find value `rate` in this scope\n  --> src/main.rs:3:5\n   |\n3  |     rate\n   |     ^^^^ not found in this scope\n\n";
        // More was printed below its last line: nobody can say that it is all.
        let mypy = "src/app.py:41: error: Name \"rate\" is not defined  [name-defined]\nFound 1 error in 1 file (checked 12 source files)\n";
        for (read, says, exits) in [
            (tsc, "41: TS2322: Type 'string'", vec![1, 0]),
            (rustc, "cannot find value `rate`", vec![1, 0]),
            (mypy, "Name \"rate\" is not defined", vec![1]),
        ] {
            for other in [
                "CONFLICT (content): Merge conflict in src/refund.py\n",
                "migration 0042 did not run\n",
            ] {
                let text = packing()
                    .replace("error: panel_412 does not fit: 3 parts are left over\n", read)
                    .replace("[700/900]", &format!("{other}[700/900]"));
                for exit in &exits {
                    let short = shortened("npm run build", &text, *exit).unwrap().text;
                    assert!(short.contains(says) && short.contains(other), "{other}: {short}");
                    assert!(count(&short) < 300, "{}: {short}", count(&short));
                }
            }
        }
    }

    #[test]
    fn a_failed_check_that_no_parser_reads_says_why_it_failed() {
        // Each line has the task in front, and one test in eight an error in its name.
        let parts = ["total", "price", "label", "order", "shelf", "ledger", "queue", "rate"];
        let does = |n: usize| match n % 8 {
            3 => "returns an error without the",
            _ => "keeps the",
        };
        let passed = |tests: std::ops::Range<usize>| -> String {
            tests
                .map(|n| {
                    let (package, first, last) = (["web", "api"][n % 2], parts[n / 8 % 8], parts[n / 64 % 8]);
                    format!(
                        "{package}:test:     \u{2713} {first} {n} {} {last} ({} ms)\n",
                        does(n),
                        n % 90
                    )
                })
                .collect()
        };
        let why = "web:test:     expect(received).toBe(expected) // Object.is equality\nweb:test:\n\
            web:test:     Expected: 12.30\nweb:test:     Received: 12.31\nweb:test:\n\
            web:test:       41 |   expect(total).toBe(12.30)\nweb:test:       at Object.<anonymous> (src/refund.test.ts:41:17)\n";
        let text = format!(
            "turbo 2.6.1\n\n\u{2022} Packages in scope: api, web\n\u{2022} Running test in 2 packages\n{}web:test:     \u{2715} refund total (3 ms)\nweb:test:\n\
             web:test:   \u{25cf} refund \u{203a} refund total\nweb:test:\n{why}{}web:test: Tests:       1 failed, 899 passed, 900 total\n\
             web:test: ERROR: command finished with error: command (/srv/web) npm run test exited (1)\n\n Tasks:    1 successful, 2 total\n\
             Cached:    0 cached, 2 total\n  Time:    4.1s\nFailed:    web#test\n",
            passed(1..600),
            passed(600..900)
        );
        assert!(count(&text) > CODEX_CUT);
        for command in ["pnpm test", "npx jest"] {
            let short = shortened(command, &text, 1).unwrap();
            assert!(short.text.contains(why), "{command}: {}", short.text);
            assert!(short.text.contains("1 failed, 899 passed") && count(&short.text) < 2_700);
        }
    }

    #[test]
    fn a_failed_run_with_no_line_that_looks_like_an_error_shows_more_than_its_end() {
        // The log of a program that has a number for the level, and a list: neither is
        // surely what a run says. In both one line in the middle tells what is wrong.
        let log = |n: usize| {
            let (level, said) = match n {
                700 => (50, "the price is negative".to_string()),
                _ => (30, format!("order {n} packed")),
            };
            format!(
                "{{\"level\": {level}, \"time\": {}, \"msg\": \"{said}\"}}\n",
                1_766_600_000_000 + n * 731
            )
        };
        let list = |n: usize| match n {
            700 => "shelf_700: 11 checks, the price is negative\n".to_string(),
            _ => format!("shelf_{n}: {} checks, all right\n", n % 20 + 2),
        };
        let texts: [&dyn Fn(usize) -> String; 2] = [&log, &list];
        for line in texts {
            let text: String = (0..1_400).map(line).collect();
            assert!(count(&text) > CODEX_CUT);
            let short = shortened("npm test", &text, 1).unwrap();
            assert!(short.text.contains("the price is negative"), "{}", short.text);
            assert!(short.text.starts_with(&line(0)) && short.text.ends_with(&line(1_399)));
            assert!(count(&short.text) < 2_700);
            // One that went well stays whole.
            assert_eq!(shortened("npm test", &text, 0), None);
        }
    }

    #[test]
    fn a_long_run_of_the_same_lines_is_counted() {
        let same = "waiting for the database\n".repeat(20_000);
        let bar: String = (0..20_000).map(|n| format!("\r{:3}% done", n / 200)).collect();
        for exit in [0, 1] {
            let short = shortened("make check", &format!("{same}{bar}\nready\n"), exit).unwrap();
            assert_eq!(short.what, "as a terminal shows it, repeated lines counted");
            assert_eq!(
                short.text,
                "waiting for the database\nargus: the line above repeats 19999 more times\n 99% done\nready\n"
            );
        }
        // What Codex would show whole is left to the proxy.
        assert_eq!(shortened("make check", &same[..25 * 1_000], 1), None);
        let red = "\u{1b}[31mGET /orders 200\u{1b}[0m\n".repeat(6);
        assert_eq!(shortened("docker logs shop", &red, 0), None);
    }

    #[test]
    fn what_macos_says_in_a_sandbox_is_left_out() {
        let log: String = (0..20)
            .map(|n| format!("commit {n:040x}\nAuthor: Ada <ada@example.com>\nDate:   Mon Dec 21 10:00:00 2026 +0900\n\n    Subject {n}\n\n"))
            .collect();
        let twice = NOTES_OF_GIT.repeat(2);
        let short = shortened("git log -20", &format!("{twice}{log}"), 0).unwrap();
        assert!(
            short.text.starts_with("000000000 2026-12-21 Subject 0\n"),
            "{}",
            short.text
        );
        assert_eq!(
            short.what,
            "commits as name, day and subject, all by Ada; 8 macOS lines about a cache file left out"
        );

        // A short output that nothing else is left out of.
        let status = "On branch main\nnothing to commit, working tree clean\n";
        let short = shortened("git status", &format!("{twice}{status}"), 0).unwrap();
        assert_eq!(
            (short.text.as_str(), short.what.as_str()),
            (status, "8 macOS lines about a cache file left out")
        );
        assert!(closed(&short, count(&format!("{twice}{status}")), Some("/tmp/a.txt")).is_some());

        // Programs that a runner started say it too, between its own lines.
        let make = format!(
            "cc -c a.c\n{}a.c:1:1: error: unknown type name 'x'\nmake: *** [a.o] Error 1\n",
            twice.replace("git: ", "cc: ")
        );
        let short = shortened("make check", &make, 2).unwrap();
        assert!(
            !short.text.contains("xcrun_db") && !short.text.contains("DVT"),
            "{}",
            short.text
        );
        assert!(short.text.contains("unknown type name 'x'"), "{}", short.text);

        // Lines about anything else stay.
        for other in [
            "git: warning: confstr() failed",
            "git: error: couldn't create cache file '/srv/other.db' (errno=Operation not permitted)",
            "2026-12-23 00:58:06.890 xcodebuild[64310:212504263] error: no such scheme",
            "+git: error: couldn't create cache file '/tmp/xcrun_db-LnO1CJGY' (errno=Operation not permitted)",
        ] {
            assert_eq!(without_notes(other, usize::MAX, true), (other.into(), 0));
        }
    }

    #[test]
    fn such_lines_stay_where_somebody_looks_for_them() {
        let found = NOTES_OF_GIT.repeat(6);
        for command in [
            "grep -h xcrun_db build.log ci.log",
            "rg -IN DVT logs",
            "docker logs build",
            "gh run view 7 --log",
        ] {
            let words: Vec<String> = command.split(' ').map(str::to_string).collect();
            let family = crate::family::family(&words).unwrap_or_else(|| panic!("{command}"));
            let ended = Ended {
                exit: Some(0),
                nested: true,
            };
            let said = shorten(&family, &words, &found, ended)
                .map(|short| short.what)
                .unwrap_or_default();
            assert!(!said.contains("macOS"), "{command}: {said}");
        }
        // git says them itself, before it searches.
        let lines: String = (0..20).map(|n| format!("src/a.rs:{n}:total += {n};\n")).collect();
        let short = shortened("git grep -n total", &format!("{found}{lines}"), 0).unwrap();
        assert_eq!(short.what, "8 macOS lines about a cache file left out");
        assert_eq!(short.text, format!("{}{lines}", NOTES_OF_GIT.repeat(4)));
    }

    #[test]
    fn a_search_in_a_script_shows_first_what_defines_the_name() {
        let uses: String = (0..60)
            .map(|n| format!("src/shop_{}.py:{n}:    order = create_order(payload, {n})\n", n / 6))
            .collect();
        let text = format!("{uses}src/zones.py:9:def create_order(payload, at):\n");
        let words: Vec<String> = "rg -n create_order src".split(' ').map(str::to_string).collect();
        let family = crate::family::family(&words).unwrap();
        let ended = Ended {
            exit: Some(0),
            nested: true,
        };
        let short = shorten(&family, &words, &text, ended).unwrap();
        assert!(
            short.text.starts_with("src/zones.py:9:def create_order("),
            "{}",
            short.text
        );
        assert!(
            short
                .what
                .starts_with("25 of 61 matching lines shown, from 9 of 11 files."),
            "{}",
            short.what
        );
    }

    #[test]
    fn a_patch_behind_such_lines_names_its_place_in_the_whole_output() {
        let body: String = (0..200).map(|n| format!("+line {n} of the change\n")).collect();
        let whole = format!(
            "{NOTES_OF_GIT}warning: in the working copy of 'x', CRLF will be replaced by LF\ndiff --git a/Cargo.lock b/Cargo.lock\nindex 1..2 100644\n--- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1,0 +1,200 @@\n{body}"
        );
        let short = shortened("git diff", &whole, 0).unwrap();
        assert_eq!(
            short.text,
            "warning: in the working copy of 'x', CRLF will be replaced by LF\nCargo.lock +200 -0, a lock file (6-210)\n"
        );
        let lines: Vec<&str> = whole.lines().collect();
        assert_eq!(lines[5], "diff --git a/Cargo.lock b/Cargo.lock");
        assert_eq!(lines.len(), 210);
    }

    #[test]
    fn a_text_about_shortened_output_is_not_one() {
        let body: String = (0..200)
            .map(|n| format!("+    assert!(text.contains(\"[rtk:{n}\"));\n"))
            .collect();
        let patch = format!("diff --git a/Cargo.lock b/Cargo.lock\nindex 1..2 100644\n--- a/Cargo.lock\n+++ b/Cargo.lock\n@@ -1,0 +1,200 @@\n{body}");
        assert!(shortened("git diff", &patch, 0).is_some());
        // Of a program that runs others it can be one.
        let ran = format!(
            "{}\nrtk recall 0123abcdef\n",
            "step of the build that says little\n".repeat(80)
        );
        assert_eq!(shortened("npm test", &ran, 0), None);
    }

    #[test]
    fn names_stand_under_their_folder() {
        let (text, left_out) = by_folder(&files(&["a/x.rs", "b/y.rs", "a/z.rs", "top"]), 1000);
        assert_eq!(text, "a/ x.rs z.rs\nb/ y.rs\n./ top\n");
        assert_eq!(left_out, None);
    }

    #[test]
    fn a_long_list_keeps_fewer_names_then_only_counts() {
        let many: Vec<String> = (0..30)
            .flat_map(|d| (0..40).map(move |f| format!("crate_{d}/src/some_long_name_{f}.rs")))
            .collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let list = files(&many);
        let (text, what) = by_folder(&list, 4000);
        assert!(text.starts_with("crate_0/src/ some_long_name_0.rs"), "{text}");
        assert!(text.contains(" +28 more\n"), "{text}");
        assert!(what.is_some_and(|l| l.some_names && l.what == "at most 12 names of each folder"));
        let (text, what) = by_folder(&list, 400);
        assert!(text.starts_with("crate_0/src/ 40 entries\n"), "{text}");
        assert!(what.is_some_and(|l| !l.some_names && l.what == "only the number of entries in each folder"));
    }

    #[test]
    fn many_folders_are_counted_from_the_top() {
        let many: Vec<String> = (0..900)
            .map(|d| format!("vendor/lib_{}/part_{d}/src/a.c", d % 9))
            .collect();
        let many: Vec<&str> = many.iter().map(String::as_str).collect();
        let (text, what) = by_folder(&files(&many), 300);
        assert_eq!(text.lines().count(), 9, "{text}");
        assert!(text.contains("vendor/lib_0/ 100 entries\n"), "{text}");
        assert!(what.is_some_and(|l| l.what == "only the number of entries below each folder, 2 deep"));
    }

    #[test]
    fn the_closing_line_counts_itself_and_small_gains_are_left() {
        let whole = "one line of the output that says something\n".repeat(60);
        let short = Short::new(
            "one line of the output that says something",
            "59 repeated lines left out",
        );
        let out = closed(&short, count(&whole), Some("/tmp/argus-501/0123456789.txt")).expect("worth it");
        let marks = wrapped::marks(&out);
        assert_eq!(marks.len(), 1);
        assert_eq!(marks[0].whole, count(&whole));
        assert!(marks[0].shown.abs_diff(count(&out)) <= 2, "{marks:?} {}", count(&out));
        // Almost as long as the whole: not worth a changed output.
        let near = Short::new(
            whole.lines().take(50).collect::<Vec<_>>().join("\n"),
            "ten lines left out",
        );
        assert_eq!(closed(&near, count(&whole), None), None);
        // Too small to touch.
        assert_eq!(closed(&short, count(&"a few words\n".repeat(20)), None), None);
    }
}
