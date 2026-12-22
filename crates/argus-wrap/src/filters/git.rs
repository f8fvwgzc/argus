//! `git log`, `git status`, and patches (`git diff`, `git show`, `git log -p`).

use super::{by_folder, Short, CODEX_CUT};
use argus_retrieve::budget::count;
use regex::Regex;
use std::ops::Range;
use std::sync::LazyLock;

static COMMIT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^commit ([0-9a-f]{7,64})(?: \(([^)]*)\))?$").expect("the pattern is a valid regex"));

/// A line of `--stat`: the path and the count, then a bar of `+` and `-`.
static STAT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^( .*\| +\d+) [+-]+$").expect("the pattern is a valid regex"));

/// With more commits than this only the subject of each is kept.
const WITH_BODIES: usize = 5;
/// Characters kept of a commit's name.
const HASH: usize = 9;

/// What git says on standard error before its output, and the output.
fn remarks(text: &str) -> (&str, &str) {
    let said = |line: &&str| {
        ["git: ", "warning: ", "hint: "]
            .iter()
            .any(|start| line.starts_with(start))
    };
    let end = text.split_inclusive('\n').take_while(said).map(str::len).sum();
    text.split_at(end)
}

#[derive(Default)]
struct Commit<'a> {
    hash: &'a str,
    refs: Option<&'a str>,
    author: &'a str,
    date: String,
    merge: bool,
    /// The headers are over.
    message_begun: bool,
    message: Vec<&'a str>,
    /// What `--stat`, `--name-only` and the like print after the message.
    after: Vec<&'a str>,
}

/// `Mon Dec 21 10:00:00 2026 +0900` or `2026-12-21 10:00:00 +0900` as `2026-12-21`.
fn day(date: &str) -> String {
    let words: Vec<&str> = date.split_whitespace().collect();
    if let [_, month, day, time, year, _] = words.as_slice() {
        const MONTHS: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        if let (Some(m), Ok(d), true) = (
            MONTHS.iter().position(|m| m == month),
            day.parse::<u8>(),
            time.contains(':'),
        ) {
            return format!("{year}-{:02}-{d:02}", m + 1);
        }
    }
    let first = words.first().copied().unwrap_or("");
    let iso = first.split('T').next().unwrap_or(first);
    let is_iso = iso.len() == 10 && iso.bytes().filter(|b| *b == b'-').count() == 2;
    if is_iso && iso.bytes().all(|b| b.is_ascii_digit() || b == b'-') {
        iso.to_string()
    } else {
        date.trim().to_string()
    }
}

/// A line of a list of changed files, without the bar of `--stat`.
fn without_bar(line: &str) -> &str {
    STAT.captures(line).and_then(|c| c.get(1)).map_or(line, |m| m.as_str())
}

/// `git log` in its long form: one line per commit with its name, day, author
/// and subject. Of a few commits the messages stay whole; of many, a commit
/// says how many lines its message had. Lists of changed files stay.
pub fn log(text: &str) -> Option<Short> {
    let (said, text) = remarks(text);
    let mut commits: Vec<Commit> = Vec::new();
    for line in text.lines() {
        if let Some(c) = COMMIT.captures(line) {
            commits.push(Commit {
                hash: c.get(1)?.as_str(),
                refs: c.get(2).map(|m| m.as_str()),
                ..Commit::default()
            });
            continue;
        }
        // Something before the first commit: not a plain log.
        let commit = commits.last_mut()?;
        if !commit.message_begun {
            if line.trim().is_empty() {
                commit.message_begun = true;
            } else if let Some(author) = line.strip_prefix("Author:") {
                let author = author.trim();
                commit.author = author.rsplit_once(" <").map_or(author, |(name, _)| name);
            } else if let Some(date) = line.strip_prefix("Date:").or_else(|| line.strip_prefix("AuthorDate:")) {
                commit.date = day(date);
            } else if line.starts_with("Merge:") {
                commit.merge = true;
            } else if !(line.starts_with("Commit:") || line.starts_with("CommitDate:")) {
                return None;
            }
            continue;
        }
        if let Some(message) = line.strip_prefix("    ").filter(|_| commit.after.is_empty()) {
            commit.message.push(message);
        } else if line.trim().is_empty() {
            if commit.after.is_empty() {
                commit.message.push("");
            }
        } else if line.starts_with("diff --") {
            // Patches: `patch` reads those.
            return None;
        } else {
            commit.after.push(line);
        }
    }
    let (first, rest) = commits.split_first()?;
    let same_author = rest.iter().all(|c| c.author == first.author);
    let many = commits.len() > WITH_BODIES;
    let mut out = said.to_string();
    let mut bodies = 0;
    let mut bars = false;
    for c in &commits {
        let mut message = c.message.iter().copied().skip_while(|l| l.trim().is_empty());
        let subject = message.next().unwrap_or("(no message)");
        let body: Vec<&str> = message.collect();
        let body_lines = body.iter().filter(|l| !l.trim().is_empty()).count();
        out.push_str(&c.hash[..c.hash.len().min(HASH)]);
        out.push(' ');
        out.push_str(&c.date);
        if !same_author {
            out.push_str(&format!(" {}:", c.author));
        }
        out.push(' ');
        out.push_str(subject);
        if let Some(refs) = c.refs {
            out.push_str(&format!(" ({refs})"));
        }
        if c.merge {
            out.push_str(" [merge]");
        }
        if many && body_lines > 0 {
            out.push_str(&format!(" [+{body_lines} lines]"));
            bodies += 1;
        }
        out.push('\n');
        if !many && body_lines > 0 {
            for line in body.join("\n").trim_matches('\n').lines() {
                if !line.is_empty() {
                    out.push_str("  ");
                    out.push_str(line);
                }
                out.push('\n');
            }
        }
        for line in &c.after {
            let short = without_bar(line);
            bars |= short.len() < line.len();
            out.push_str(if short.starts_with(' ') { "" } else { " " });
            out.push_str(short);
            out.push('\n');
        }
    }
    let mut what = String::from("commits as name, day");
    if same_author {
        what.push_str(&format!(" and subject, all by {}", first.author));
    } else {
        what.push_str(", author and subject");
    }
    if bodies > 0 {
        what.push_str("; [+N lines] is a message left out");
    }
    if bars {
        what.push_str("; change bars left out");
    }
    Some(Short::new(out, what))
}

/// `git diff --stat` and the like: without the bars of `+` and `-`.
pub fn stat(text: &str) -> Option<Short> {
    let mut bars = 0;
    let lines: Vec<&str> = text
        .lines()
        .map(|line| {
            let short = without_bar(line);
            bars += usize::from(short.len() < line.len());
            short
        })
        .collect();
    (bars >= 20).then(|| Short::new(lines.join("\n") + "\n", "change bars left out"))
}

/// Entries of a list that go together under one mark, at least this many
/// before the list is folded.
const FOLD_FROM: usize = 30;

/// `git status`, long or short: a long list of files with each folder written
/// once, and without git's hints on what to type next.
pub fn status(text: &str) -> Option<Short> {
    let lines: Vec<&str> = text.lines().collect();
    let entries = lines.iter().filter(|l| entry(l).is_some()).count();
    let mut out = String::new();
    let mut hints = 0;
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim_start();
        if trimmed.starts_with("(use \"git") || trimmed.starts_with("(create/copy files") {
            hints += 1;
            i += 1;
            continue;
        }
        let Some((mark, _)) = entry(line).filter(|_| entries >= FOLD_FROM) else {
            out.push_str(line);
            out.push('\n');
            i += 1;
            continue;
        };
        // The run of entries with the same mark.
        let run: Vec<(String, String)> = lines[i..]
            .iter()
            .map_while(|l| entry(l).filter(|(m, _)| *m == mark))
            .map(|(_, path)| {
                let end = path.trim_end_matches('/').rfind('/').map_or(0, |at| at + 1);
                (path[..end].to_string(), path[end..].to_string())
            })
            .collect();
        i += run.len();
        // A name with a space would not read back: such a run stays as it is.
        if run.len() < 2 || run.iter().any(|(d, n)| d.contains(' ') || n.contains(' ')) {
            for line in &lines[i - run.len()..i] {
                out.push_str(line);
                out.push('\n');
            }
            continue;
        }
        let (folded, _) = by_folder(&run, usize::MAX);
        for line in folded.lines() {
            out.push_str(mark);
            out.push_str(line);
            out.push('\n');
        }
    }
    let what = match (entries >= FOLD_FROM, hints > 0) {
        (true, _) => "files of one folder on one line: `dir/ a b` is dir/a and dir/b",
        (false, true) => "git's hints left out",
        (false, false) => return None,
    };
    Some(Short::new(out, what))
}

/// A file in `git status`: its mark (`\tmodified:   `, `\t`, ` M `) and its path.
fn entry(line: &str) -> Option<(&str, &str)> {
    static LONG: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"^(\t(?:(?:new file|modified|deleted|typechange|both \w+|\w+ by \w+): +)?)([^\s].*)$")
            .expect("the pattern is a valid regex")
    });
    static SHORT: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^([ MTADUC?!]{2} )([^\s].*)$").expect("the pattern is a valid regex"));
    let c = LONG.captures(line).or_else(|| SHORT.captures(line))?;
    let (mark, path) = (c.get(1)?.as_str(), c.get(2)?.as_str());
    // A rename names two files.
    (!path.contains(" -> ") && !path.starts_with('"')).then_some((mark, path))
}

// ---------------------------------------------------------------------------
// Patches
// ---------------------------------------------------------------------------

/// Tokens of the patches shown whole. More than this, with what the command
/// prints around them, and Codex would cut the output in the middle.
const PATCH_TOKENS: usize = CODEX_CUT - 2_000;
/// A file's patch of fewer lines is shown whatever it is.
const SMALL: usize = 15;
/// A deleted file, or one that says it is generated, of more lines is left out.
const LONG: usize = 40;

/// The patch of one file.
struct File<'a> {
    path: &'a str,
    /// Its lines in the output, from 0.
    lines: Range<usize>,
    /// Where each hunk starts.
    hunks: Vec<usize>,
    /// Lines of the hunks that were added or removed, by their place.
    changes: Vec<(usize, Change)>,
    deleted: bool,
    /// Its path before it was renamed or copied.
    old: Option<&'a str>,
    /// What the header says besides the path: `new`, `renamed`, `binary`.
    kind: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Change {
    Added,
    Removed,
}

impl File<'_> {
    /// Lines added and removed from the line `from` of the output on.
    fn size(&self, from: usize) -> (usize, usize) {
        let of = |kind| self.changes.iter().filter(|(at, k)| *at >= from && *k == kind).count();
        (of(Change::Added), of(Change::Removed))
    }
}

enum Part<'a> {
    /// Lines between patches: a commit and its message.
    Text(Range<usize>),
    File(File<'a>),
}

fn starts_file(line: &str) -> bool {
    starts_plain(line) || line.starts_with("diff --cc ") || line.starts_with("diff --combined ")
}

/// The patch of a file against one other, not that of a merge.
fn starts_plain(line: &str) -> bool {
    line.starts_with("diff --git ")
}

/// The rest of the first header line that starts with one of `with`: a path,
/// which git quotes when it has unusual characters.
fn path_after<'a>(header: &[&'a str], with: &[&str]) -> Option<&'a str> {
    let line = |start: &&str| header.iter().find_map(|l| l.strip_prefix(*start));
    with.iter().find_map(line).map(unquoted)
}

fn unquoted(path: &str) -> &str {
    // git ends a path that has a blank with a tab.
    let path = path.trim_end_matches('\t');
    path.strip_prefix('"').and_then(|p| p.strip_suffix('"')).unwrap_or(path)
}

/// The path of a file, from its header: the new one, if it has two.
fn path_of<'a>(header: &[&'a str]) -> &'a str {
    if let Some(path) = path_after(header, &["rename to ", "copy to ", "diff --cc ", "diff --combined "]) {
        return path;
    }
    // `diff --git a/x.rs b/x.rs` has the same path twice, each behind its side
    // (`i/` and `w/` with `diff.mnemonicPrefix`), or as it is with `--no-prefix`.
    let names = header.first().and_then(|l| l.strip_prefix("diff --git ")).unwrap_or("");
    let half = names.len() / 2;
    if let (Some(old), Some(new)) = (names.get(..half), names.get(half..).and_then(|n| n.strip_prefix(' '))) {
        let (old, new) = (unquoted(old), unquoted(new));
        if old == new {
            return new;
        }
        let path = |p: &'a str| p.get(1..).and_then(|p| p.strip_prefix('/'));
        if let Some(path) = path(new).filter(|p| path(old) == Some(*p)) {
            return path;
        }
    }
    let named = |start| path_after(header, &[start]).filter(|p| *p != "/dev/null");
    let (Some(old), Some(new)) = (named("--- "), named("+++ ")) else {
        return named("+++ ").or_else(|| named("--- ")).unwrap_or(names);
    };
    // Two paths (`--no-index`, or two blobs), each behind its side; `-R` turns them round.
    let is = |a: &str, b: &str| old.starts_with(a) && new.starts_with(b);
    let sides = [
        ("a/", "b/"),
        ("i/", "w/"),
        ("c/", "i/"),
        ("c/", "w/"),
        ("o/", "w/"),
        ("1/", "2/"),
    ];
    match sides.iter().any(|(a, b)| is(a, b) || is(b, a)) {
        true => &new[2..],
        false => new,
    }
}

/// A line git writes between `diff --git` and the first hunk of a file.
fn is_header(line: &str) -> bool {
    [
        "index ",
        "mode ",
        "old mode ",
        "new mode ",
        "new file mode ",
        "deleted file mode ",
        "similarity index ",
        "dissimilarity index ",
        "rename from ",
        "rename to ",
        "copy from ",
        "copy to ",
        "--- ",
        "+++ ",
        "Binary files ",
        "GIT binary patch",
    ]
    .iter()
    .any(|start| line.starts_with(start))
}

/// The end of the data after `GIT binary patch`: a block for each direction,
/// each up to a blank line.
fn binary_end(lines: &[&str], mut i: usize) -> usize {
    for _ in 0..2 {
        let is_block = |l: &&str| l.starts_with("literal ") || l.starts_with("delta ");
        if !lines.get(i).is_some_and(is_block) {
            break;
        }
        while lines.get(i).is_some_and(|l| !l.is_empty()) {
            i += 1;
        }
        i = (i + 1).min(lines.len());
    }
    i
}

/// What a file's header says about it besides its path, in the words that go
/// after its size.
fn kind_of(header: &[&str]) -> Vec<String> {
    let after = |start: &str| header.iter().find_map(|l| l.strip_prefix(start));
    let mut out = Vec::new();
    if after("new file mode ").is_some() {
        out.push("new".to_string());
    }
    if after("deleted file mode ").is_some() {
        out.push("deleted".to_string());
    }
    if after("rename from ").is_some() {
        out.push("renamed".to_string());
    }
    if after("copy from ").is_some() {
        out.push("copied".to_string());
    }
    if let (Some(old), Some(new)) = (after("old mode "), after("new mode ")) {
        out.push(format!("mode {old} to {new}"));
    } else if let Some(modes) = after("mode ") {
        out.push(format!("mode {modes}"));
    }
    if after("Binary files ").is_some() || after("GIT binary patch").is_some() {
        out.push("binary".to_string());
    }
    out
}

/// The lines a hunk still has of each old file and of the new one, from its
/// first line: `@@ -1,5 +1,9 @@`, or `@@@ -1,5 -1,4 +1,9 @@@` in the patch of a
/// merge, which has one column of signs for each old file.
fn hunk_sizes(line: &str) -> Option<(Vec<usize>, usize)> {
    let signs = line.bytes().take_while(|b| *b == b'@').count();
    let ranges = line.get(signs..)?.split(&line[..signs]).next()?;
    let (mut old, mut new) = (Vec::new(), None);
    for range in ranges.split_whitespace() {
        let lines = |r: &str| r.split_once(',').map_or(Some(1), |(_, n)| n.parse::<usize>().ok());
        match (range.strip_prefix('-'), range.strip_prefix('+')) {
            (Some(r), _) => old.push(lines(r)?),
            (_, Some(r)) => new = Some(lines(r)?),
            _ => return None,
        }
    }
    (signs >= 2 && old.len() + 1 == signs).then_some((old, new?))
}

/// The line after the hunk that starts at `i`: it says itself how many lines it
/// has. What was added and removed is noted in `changes`. `None` when the lines
/// after it are not the ones it speaks of: a diff by words, or with other signs.
fn hunk_end(lines: &[&str], i: usize, changes: &mut Vec<(usize, Change)>) -> Option<usize> {
    let (mut old, mut new) = hunk_sizes(lines[i])?;
    let mut at = i + 1;
    while new > 0 || old.iter().any(|n| *n > 0) {
        let line = lines.get(at)?;
        let columns = &line.as_bytes()[..line.len().min(old.len())];
        if !columns.iter().all(|c| matches!(c, b' ' | b'+' | b'-')) {
            // `\ No newline at end of file`
            if !line.starts_with('\\') {
                return None;
            }
            at += 1;
            continue;
        }
        // git can be told to write an unchanged blank line without its blanks.
        let sign = |k: usize| columns.get(k).copied().unwrap_or(b' ');
        let removed = columns.contains(&b'-');
        for (k, left) in old.iter_mut().enumerate() {
            if sign(k) == if removed { b'-' } else { b' ' } {
                *left = left.saturating_sub(1);
            }
        }
        if removed {
            changes.push((at, Change::Removed));
        } else {
            new = new.saturating_sub(1);
            if columns.contains(&b'+') {
                changes.push((at, Change::Added));
            }
        }
        at += 1;
    }
    if lines.get(at).is_some_and(|l| l.starts_with('\\')) {
        at += 1;
    }
    Some(at)
}

/// The patches among the lines. `None` when one is not as git writes them.
fn parts<'a>(lines: &[&'a str]) -> Option<Vec<Part<'a>>> {
    let mut out: Vec<Part> = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let from = i;
        if !starts_file(lines[i]) {
            while i < lines.len() && !starts_file(lines[i]) {
                i += 1;
            }
            out.push(Part::Text(from..i));
            continue;
        }
        i += 1;
        while i < lines.len() && is_header(lines[i]) {
            i += 1;
        }
        let header = &lines[from..i];
        if header.last().is_some_and(|l| l.starts_with("GIT binary patch")) {
            i = binary_end(lines, i);
        }
        let (mut hunks, mut changes) = (Vec::new(), Vec::new());
        while lines.get(i).is_some_and(|l| l.starts_with("@@")) {
            hunks.push(i);
            i = hunk_end(lines, i, &mut changes)?;
        }
        let mut kind = kind_of(header);
        if !starts_plain(lines[from]) && lines[from..i].iter().any(|l| l.starts_with("++<<<<<<<")) {
            kind.push("in conflict".to_string());
        }
        out.push(Part::File(File {
            path: path_of(header),
            lines: from..i,
            hunks,
            changes,
            deleted: header.iter().any(|l| l.starts_with("deleted file mode")),
            old: path_after(header, &["rename from ", "copy from "]),
            kind,
        }));
    }
    Some(out)
}

/// Files nobody reads a patch of: package locks, bundles, source maps. In
/// words that go after the size.
fn made_by_a_tool(path: &str) -> Option<&'static str> {
    const LOCKS: [&str; 16] = [
        "Cargo.lock",
        "package-lock.json",
        "npm-shrinkwrap.json",
        "pnpm-lock.yaml",
        "yarn.lock",
        "bun.lock",
        "bun.lockb",
        "poetry.lock",
        "uv.lock",
        "Pipfile.lock",
        "Gemfile.lock",
        "composer.lock",
        "go.sum",
        "flake.lock",
        "Podfile.lock",
        "gradle.lockfile",
    ];
    let name = path.rsplit('/').next().unwrap_or(path);
    if LOCKS.contains(&name) {
        return Some(", a lock file");
    }
    if [".min.js", ".min.css", ".map", ".bundle.js"]
        .iter()
        .any(|e| name.ends_with(e))
    {
        return Some(", a built file");
    }
    if path.split('/').any(|p| p == "node_modules") {
        return Some(", an installed package");
    }
    None
}

/// Lines at the top of a file where a tool says that it wrote it: after a
/// licence, if there is one.
const TOP: usize = 40;

/// The file says a tool wrote it: a comment in its first lines begins with the
/// mark. The mark in another place, such as a string of the program that
/// writes such files, says nothing about the file it is in.
fn says_generated(file: &File, lines: &[&str]) -> bool {
    static AT_THE_TOP: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^@@ -[01](?:,\d+)? \+1(?:,\d+)? @@").expect("the pattern is a valid regex"));
    static MARK: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(
            r"^[ +]\s*(?://+|/\*+|\*|#+|--|;+|<!--|%)!?\s*(?:(?:This file (?:is|was) )?(?:automatically )?@generated\b|Code generated .*DO NOT EDIT)",
        )
        .expect("the pattern is a valid regex")
    });
    let Some(first) = file.hunks.first().filter(|at| AT_THE_TOP.is_match(lines[**at])) else {
        return false;
    };
    lines[first + 1..file.lines.end]
        .iter()
        .take(TOP)
        .any(|l| MARK.is_match(l))
}

fn joined(lines: &[&str]) -> String {
    let mut out = lines.join("\n");
    out.push('\n');
    out
}

/// A path and the one it had before, as git's own `--stat` writes them:
/// `src/{old => new}/a.rs`.
fn moved(old: &str, new: &str) -> String {
    let same =
        |a: &mut dyn Iterator<Item = u8>, b: &mut dyn Iterator<Item = u8>| a.zip(b).take_while(|(a, b)| a == b).count();
    let start = same(&mut old.bytes(), &mut new.bytes());
    // Only whole parts of a path: up to a `/`, and from one on.
    let start = old.as_bytes()[..start]
        .iter()
        .rposition(|b| *b == b'/')
        .map_or(0, |at| at + 1);
    let (from, to) = (&old[start..], &new[start..]);
    let end = same(&mut from.bytes().rev(), &mut to.bytes().rev());
    let end = from.as_bytes()[from.len() - end..]
        .iter()
        .position(|b| *b == b'/')
        .map_or(0, |at| end - at);
    let (from, rest) = from.split_at(from.len() - end);
    let to = &to[..to.len() - end];
    if start == 0 && end == 0 {
        format!("{from} => {to}")
    } else {
        format!("{}{{{from} => {to}}}{rest}", &old[..start])
    }
}

/// How a file that is left out is named from the line `from` on: its size, what
/// happened to it, why it is left out, and its lines in the whole output, which
/// has `before` lines more in front.
fn named(file: &File, reason: &str, from: usize, before: usize) -> String {
    let mut out = file
        .old
        .map_or_else(|| file.path.to_string(), |old| moved(old, file.path));
    // `+0 -0` beside `renamed` or `binary` says nothing, or looks like no change.
    let (added, removed) = file.size(from);
    if added + removed > 0 || file.kind.is_empty() {
        out.push_str(&format!(" +{added} -{removed}"));
    }
    for kind in file.kind.iter().filter(|k| !(reason == DELETED && *k == "deleted")) {
        out.push_str(", ");
        out.push_str(kind);
    }
    if reason != NO_ROOM {
        out.push_str(reason);
    }
    out.push_str(&format!(" ({}-{})\n", before + from + 1, before + file.lines.end));
    out
}

/// Why a file is left out that would be shown if there were room.
const NO_ROOM: &str = "no room";
const DELETED: &str = ", a deleted file";

/// Why the patch of this file is not worth its room.
fn not_worth_reading(file: &File, lines: &[&str]) -> Option<&'static str> {
    let long = file.lines.len();
    if long <= SMALL {
        return None;
    }
    made_by_a_tool(file.path).or_else(|| {
        if long <= LONG {
            None
        } else if file.deleted {
            Some(DELETED)
        } else {
            says_generated(file, lines).then_some(", a generated file")
        }
    })
}

/// A patch, or several with their commits. The patches of lock files, of files
/// a tool writes and of deleted files become one line each. If the rest is
/// still more than Codex shows, whole files are left out instead of a cut
/// through the middle, and each is named with its size and its place in the
/// whole output, which has `before` lines in front of `text`.
pub fn patch(text: &str, before: usize) -> Option<Short> {
    // Not `lines()`: a change of line ends is all in the `\r` it takes away.
    let lines: Vec<&str> = text.strip_suffix('\n').unwrap_or(text).split('\n').collect();
    let parts = parts(&lines)?;
    let tokens = |range: &Range<usize>| count(&joined(&lines[range.clone()]));
    let mut files = 0;
    // Why each file is left out, and the tokens of what is shown.
    let mut why: Vec<Option<&str>> = Vec::with_capacity(parts.len());
    let mut size: Vec<usize> = Vec::with_capacity(parts.len());
    for part in &parts {
        let (reason, shown) = match part {
            Part::Text(range) => (None, tokens(range)),
            Part::File(f) => {
                files += 1;
                let reason = not_worth_reading(f, &lines);
                (reason, if reason.is_some() { 0 } else { tokens(&f.lines) })
            }
        };
        why.push(reason);
        size.push(shown);
    }
    let mut cut: Option<usize> = None;
    let mut room = PATCH_TOKENS;
    if size.iter().sum::<usize>() > PATCH_TOKENS {
        // Every file is named or shown: what the names take is not there for patches.
        let names: usize = parts
            .iter()
            .map(|p| match p {
                Part::Text(range) => tokens(range),
                Part::File(f) => count(&named(f, NO_ROOM, f.lines.start, before)),
            })
            .sum();
        room = PATCH_TOKENS.saturating_sub(names).max(PATCH_TOKENS / 4);
        let mut left = room;
        let mut shown = 0;
        for (k, part) in parts.iter().enumerate() {
            if !matches!(part, Part::File(_)) || why[k].is_some() {
                continue;
            }
            if size[k] <= left {
                left -= size[k];
                shown += 1;
            } else {
                why[k] = Some(NO_ROOM);
            }
        }
        // Not one file fits: the first hunks of the first one.
        if shown == 0 {
            cut = why.iter().position(|w| *w == Some(NO_ROOM));
        }
    }
    let left_out = why.iter().flatten().count();
    if left_out == 0 {
        return None;
    }
    let mut out = String::new();
    let mut in_part = false;
    for (k, part) in parts.iter().enumerate() {
        match (part, why[k]) {
            (Part::Text(range), _) => out.push_str(&joined(&lines[range.clone()])),
            (Part::File(f), None) => out.push_str(&joined(&lines[f.lines.clone()])),
            (Part::File(f), Some(reason)) => {
                let from = if cut == Some(k) {
                    first_hunks(f, &lines, room)
                } else {
                    f.lines.start
                };
                if from > f.lines.start {
                    in_part = true;
                    out.push_str(&joined(&lines[f.lines.start..from]));
                    out.push_str("the rest of ");
                }
                out.push_str(&named(f, reason, from, before));
            }
        }
    }
    let shown = files - left_out + usize::from(in_part);
    let part = if in_part { ", one of them in part" } else { "" };
    Some(Short::new(
        out,
        format!("patches of {shown} of {files} files{part}, each other one as `path +added -removed (its lines in the whole output)`"),
    ))
}

/// The end of the hunks at the start of `file` that fit in `room`. When not one
/// does, as in the patch of a large new file, that of its first lines.
fn first_hunks(file: &File, lines: &[&str], room: usize) -> usize {
    let mut end = file.lines.start;
    let mut used = 0;
    for next in file.hunks.iter().skip(1).copied().chain([file.lines.end]) {
        used += count(&joined(&lines[end..next]));
        if used > room {
            break;
        }
        end = next;
    }
    let Some(first) = file.hunks.first().filter(|_| end == file.lines.start) else {
        return end;
    };
    let mut used = 0;
    for (at, line) in lines.iter().enumerate().take(file.lines.end).skip(file.lines.start) {
        used += count(line) + 1;
        if used > room {
            // The header alone, or the first line of the hunk, is no part of a patch.
            return if at > first + 1 { at } else { file.lines.start };
        }
    }
    file.lines.end
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_git_says_first_stays_and_the_rest_is_shortened() {
        let said = "warning: unable to access '/etc/gitattributes': Permission denied\n\
                    hint: core.useBuiltinFSMonitor=true is deprecated\n";
        let log: String = (0..20)
            .map(|n| format!("commit {n:040x}\nAuthor: Ada <ada@example.com>\nDate:   Mon Dec 21 10:00:00 2026 +0900\n\n    Subject {n}\n\n"))
            .collect();
        assert_eq!(remarks(&format!("{said}{log}")), (said, log.as_str()));
        assert_eq!(remarks(&log), ("", log.as_str()));
        let words = ["git".to_string(), "log".to_string()];
        let ended = super::super::Ended {
            exit: Some(0),
            nested: false,
        };
        let short =
            super::super::shorten(&crate::family::Family::GitLog, &words, &format!("{said}{log}"), ended).unwrap();
        let rest = short.text.strip_prefix(said).expect("said first");
        assert!(rest.starts_with("000000000 2026-12-21 Subject 0\n"), "{rest}");
    }

    fn commit(n: usize, author: &str, body: &str) -> String {
        format!(
            "commit {n:040x}\nAuthor: {author} <{}@example.com>\nDate:   Mon Dec {} 10:0{}:00 2026 +0900\n\n    Subject {n}\n{body}\n",
            author.to_lowercase(),
            n % 28 + 1,
            n % 10
        )
    }

    #[test]
    fn a_long_log_becomes_one_line_per_commit() {
        let text: String = (1..=8)
            .map(|n| {
                commit(
                    n,
                    "Ada",
                    if n == 3 {
                        "    \n    Why it was done.\n    And how.\n"
                    } else {
                        ""
                    },
                )
            })
            .collect();
        let short = log(&text).unwrap();
        assert_eq!(short.text.lines().count(), 8, "{}", short.text);
        assert!(
            short.text.starts_with("000000000 2026-12-02 Subject 1\n"),
            "{}",
            short.text
        );
        assert!(
            short.text.contains(" 2026-12-04 Subject 3 [+2 lines]\n"),
            "{}",
            short.text
        );
        assert_eq!(
            short.what,
            "commits as name, day and subject, all by Ada; [+N lines] is a message left out"
        );
    }

    #[test]
    fn a_short_log_keeps_its_messages_and_authors_that_differ() {
        let text = commit(1, "Ada", "    \n    Why it was done.\n    \n    - a list\n") + &commit(2, "Ben", "");
        let short = log(&text).unwrap();
        assert_eq!(
            short.text,
            "000000000 2026-12-02 Ada: Subject 1\n  Why it was done.\n\n  - a list\n000000000 2026-12-03 Ben: Subject 2\n"
        );
        assert_eq!(short.what, "commits as name, day, author and subject");
    }

    #[test]
    fn refs_merges_and_file_lists_stay() {
        let text = "commit 6dab02298aabbccddeeff00112233445566778899 (HEAD -> main, tag: v1)\nMerge: aaa bbb\nAuthor: Ada <a@example.com>\nDate:   2026-12-21 10:00:00 +0900\n\n    Merge it\n\n src/a.rs | 12 ++++++++----\n 1 file changed, 8 insertions(+), 4 deletions(-)\n";
        let short = log(text).unwrap();
        assert_eq!(
            short.text,
            "6dab02298 2026-12-21 Merge it (HEAD -> main, tag: v1) [merge]\n src/a.rs | 12\n 1 file changed, 8 insertions(+), 4 deletions(-)\n"
        );
        assert!(short.what.ends_with("change bars left out"), "{}", short.what);
    }

    #[test]
    fn other_text_is_not_a_log() {
        for text in [
            "",
            "fatal: not a git repository",
            "* commit 6dab0229\n| Author: Ada\n",
            "6dab0229 a subject\n",
        ] {
            assert_eq!(log(text), None, "{text}");
        }
    }

    #[test]
    fn a_long_status_names_each_folder_once() {
        let mut text = String::from("On branch main\nChanges not staged for commit:\n  (use \"git add <file>...\" to update what will be committed)\n  (use \"git restore <file>...\" to discard changes in working directory)\n");
        for n in 0..25 {
            text.push_str(&format!("\tmodified:   src/deep/file_{n}.rs\n"));
        }
        text.push_str("\nUntracked files:\n  (use \"git add <file>...\" to include in what will be committed)\n");
        for n in 0..10 {
            text.push_str(&format!("\tdocs/note_{n}.md\n"));
        }
        let short = status(&text).unwrap();
        assert!(!short.text.contains("(use"), "{}", short.text);
        assert!(
            short.text.contains("\tmodified:   src/deep/ file_0.rs file_1.rs "),
            "{}",
            short.text
        );
        assert!(short.text.contains("\tdocs/ note_0.md note_1.md "), "{}", short.text);
        assert!(short
            .text
            .starts_with("On branch main\nChanges not staged for commit:\n"));
        for n in 0..25 {
            assert!(short.text.contains(&format!("file_{n}.rs")), "{n}");
        }
    }

    #[test]
    fn the_short_form_folds_too_and_odd_names_stay() {
        let mut text: String = (0..30).map(|n| format!(" M src/a{n}.rs\n")).collect();
        text.push_str("R  src/old.rs -> src/new.rs\n?? \"odd name.txt\"\n?? new dir/\n?? b/\n");
        let short = status(&text).unwrap();
        assert!(short.text.starts_with(" M src/ a0.rs a1.rs "), "{}", short.text);
        assert!(
            short
                .text
                .ends_with("R  src/old.rs -> src/new.rs\n?? \"odd name.txt\"\n?? new dir/\n?? b/\n"),
            "{}",
            short.text
        );
        assert_eq!(status(" M a.rs\n M b.rs\n"), None);
    }

    fn file_patch(path: &str, lines: usize) -> String {
        let body: String = (0..lines).map(|n| format!("+line {n} of the change\n")).collect();
        format!("diff --git a/{path} b/{path}\nindex 1..2 100644\n--- a/{path}\n+++ b/{path}\n@@ -1,0 +1,{lines} @@\n{body}")
    }

    #[test]
    fn lock_files_and_deleted_files_become_one_line() {
        let deleted: String = (0..60).map(|n| format!("-old {n}\n")).collect();
        let text = format!(
            "{}{}diff --git a/src/gone.rs b/src/gone.rs\ndeleted file mode 100644\nindex 1..0\n--- a/src/gone.rs\n+++ /dev/null\n@@ -1,60 +0,0 @@\n{deleted}",
            file_patch("src/a.rs", 3),
            file_patch("Cargo.lock", 200),
        );
        let short = patch(&text, 0).unwrap();
        assert!(short.text.starts_with(&file_patch("src/a.rs", 3)), "{}", short.text);
        assert!(
            short
                .text
                .ends_with("Cargo.lock +200 -0, a lock file (9-213)\nsrc/gone.rs +0 -60, a deleted file (214-279)\n"),
            "{}",
            short.text
        );
        assert_eq!(
            short.what,
            "patches of 1 of 3 files, each other one as `path +added -removed (its lines in the whole output)`"
        );
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[8], "diff --git a/Cargo.lock b/Cargo.lock");
        assert_eq!(lines[213], "diff --git a/src/gone.rs b/src/gone.rs");
        assert_eq!(lines.len(), 279);
    }

    #[test]
    fn a_patch_that_fits_is_left_alone() {
        let text = file_patch("src/a.rs", 100) + &file_patch("src/b.rs", 100);
        assert_eq!(patch(&text, 0), None);
        assert_eq!(patch("a\nb\n", 0), None);
    }

    #[test]
    fn more_than_codex_shows_leaves_whole_files_out() {
        let text = file_patch("src/a.rs", 100) + &file_patch("src/huge.rs", 5000) + &file_patch("src/b.rs", 100);
        let short = patch(&text, 0).unwrap();
        assert!(short.text.contains(&file_patch("src/a.rs", 100)));
        assert!(short.text.contains(&file_patch("src/b.rs", 100)));
        assert!(
            short.text.contains("\nsrc/huge.rs +5000 -0 (106-5110)\n"),
            "{}",
            &short.text[short.text.len() - 400..]
        );
        assert!(count(&short.text) < PATCH_TOKENS);
    }

    /// How `patch` names the files it leaves out, when lock file `Cargo.lock` stands
    /// beside `file`, and a file that needs all the room.
    fn names(file: &str) -> Vec<String> {
        let text = format!("{}{file}", file_patch("src/huge.rs", 5000));
        let lines: Vec<&str> = text.split('\n').collect();
        let parts = parts(&lines).unwrap_or_else(|| panic!("{file}"));
        parts
            .iter()
            .filter_map(|p| match p {
                Part::File(f) if f.path != "src/huge.rs" => Some(named(f, NO_ROOM, f.lines.start, 0)),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_path_is_read_however_git_writes_it() {
        let change = "index 1..2 100644\n";
        for (header, want) in [
            // A file in a folder that is called as a side is: with sides, and without.
            ("diff --git a/a/x.rs b/a/x.rs\n--- a/a/x.rs\n+++ b/a/x.rs\n", "a/x.rs"),
            ("diff --git a/x.rs a/x.rs\n--- a/x.rs\n+++ a/x.rs\n", "a/x.rs"),
            ("diff --git i/src/x.rs w/src/x.rs\n--- i/src/x.rs\n+++ w/src/x.rs\n", "src/x.rs"),
            ("diff --git a/two words.rs b/two words.rs\n--- a/two words.rs\t\n+++ b/two words.rs\t\n", "two words.rs"),
            (
                "diff --git \"a/caf\\303\\251.rs\" \"b/caf\\303\\251.rs\"\n--- \"a/caf\\303\\251.rs\"\n+++ \"b/caf\\303\\251.rs\"\n",
                "caf\\303\\251.rs",
            ),
            ("diff --git old/x.rs new/x.rs\n--- old/x.rs\n+++ new/x.rs\n", "new/x.rs"),
            // Two files that are not one, with sides: `--no-index`, two blobs, `-R`.
            ("diff --git a/v1/x.rs b/v2/y.rs\n--- a/v1/x.rs\n+++ b/v2/y.rs\n", "v2/y.rs"),
            ("diff --git b/v2/y.rs a/v1/x.rs\n--- b/v2/y.rs\n+++ a/v1/x.rs\n", "v1/x.rs"),
            ("diff --git 1/v1/x.rs 2/v2/y.rs\n--- 1/v1/x.rs\n+++ 2/v2/y.rs\n", "v2/y.rs"),
            ("diff --git o/v1/x.rs w/v2/y.rs\n--- o/v1/x.rs\n+++ w/v2/y.rs\n", "v2/y.rs"),
            ("diff --git x/x.rs y/y.rs\n--- x/x.rs\n+++ y/y.rs\n", "y/y.rs"),
            ("diff --cc b/x.rs\n--- a/b/x.rs\n+++ b/b/x.rs\n", "b/x.rs"),
        ] {
            let (first, rest) = header.split_once('\n').unwrap();
            let hunk = if first.contains("--cc") {
                "@@@ -1,0 -1,0 +1,1 @@@\n++x\n"
            } else {
                "@@ -1,0 +1,1 @@\n+x\n"
            };
            let [name] = &names(&format!("{first}\n{change}{rest}{hunk}"))[..] else {
                panic!("{header}")
            };
            assert_eq!(name.split(" +1 -0").next(), Some(want), "{header}");
        }
        // Renamed: the paths stand in lines of their own.
        let moved = "diff --git \"a/src/caf\\303\\251.rs\" b/src/tea.rs\nsimilarity index 100%\nrename from \"src/caf\\303\\251.rs\"\nrename to src/tea.rs\n";
        assert_eq!(
            names(moved),
            ["src/{caf\\303\\251.rs => tea.rs}, renamed (5006-5009)\n"]
        );
        let moved = "diff --git a/x.rs a/b/x.rs\nsimilarity index 90%\nrename from a/x.rs\nrename to a/b/x.rs\nindex 1..2 100644\n--- a/x.rs\n+++ a/b/x.rs\n@@ -1,1 +1,1 @@\n-x\n+y\n";
        assert!(
            names(moved)[0].starts_with("a/{x.rs => b/x.rs} +1 -1, renamed ("),
            "{:?}",
            names(moved)
        );
    }

    #[test]
    fn a_patch_by_words_is_left_alone() {
        // The hunk speaks of lines, and what follows are other ones.
        let words = format!(
            "{}diff --git a/x.md b/x.md\nindex 1..2 100644\n--- a/x.md\n+++ b/x.md\n@@ -1,3 +1,3 @@\nA line [-went-]{{+goes+}} here\n and there\n",
            file_patch("Cargo.lock", 200)
        );
        assert_eq!(patch(&words, 0), None);
        let signs = file_patch("Cargo.lock", 200).replace("\n+line", "\n>line");
        assert_eq!(patch(&signs, 0), None);
        let cut = file_patch("Cargo.lock", 200);
        assert_eq!(patch(&cut[..cut.len() - 40], 0), None);
        // As git writes it: lines without an end, a blank line without its blank.
        let odd = format!(
            "{}diff --git a/x b/x\nindex 1..2 100644\n--- a/x\n+++ b/x\n@@ -1,3 +1,3 @@\n a\n\n-b\n\\ No newline at end of file\n+c\n\\ No newline at end of file\n",
            file_patch("Cargo.lock", 200)
        );
        assert!(patch(&odd, 0).is_some());
    }

    #[test]
    fn the_lines_named_are_those_of_the_whole_output() {
        let text = file_patch("src/a.rs", 3) + &file_patch("Cargo.lock", 200);
        let whole = format!("a note\nanother one\n{text}");
        let short = patch(&text, 2).unwrap();
        assert!(
            short.text.ends_with("Cargo.lock +200 -0, a lock file (11-215)\n"),
            "{}",
            short.text
        );
        let lines: Vec<&str> = whole.lines().collect();
        assert_eq!(lines[10], "diff --git a/Cargo.lock b/Cargo.lock");
        assert_eq!(lines.len(), 215);
    }

    #[test]
    fn what_happened_to_a_file_is_in_its_name() {
        for (patch, want) in [
            (
                "diff --git a/src/old/a.rs b/src/new/a.rs\nsimilarity index 100%\nrename from src/old/a.rs\nrename to src/new/a.rs\n",
                "src/{old => new}/a.rs, renamed (5006-5009)\n",
            ),
            (
                "diff --git a/run.sh b/run.sh\nold mode 100644\nnew mode 100755\n",
                "run.sh, mode 100644 to 100755 (5006-5008)\n",
            ),
            (
                "diff --git a/logo.png b/logo.png\nnew file mode 100644\nindex 000..1f2\nBinary files /dev/null and b/logo.png differ\n",
                "logo.png, new, binary (5006-5009)\n",
            ),
            (
                "diff --git a/x.lock b/x.lock\ndeleted file mode 100644\nindex 1f2..000\n--- a/x.lock\n+++ /dev/null\n@@ -1,2 +0,0 @@\n-a\n-b\n",
                "x.lock +0 -2, deleted (5006-5013)\n",
            ),
            (
                "diff --git a/a b/a\nindex 1..2 100644\nGIT binary patch\nliteral 3\nKcmZ\n\nliteral 2\nJcmZ\n\n",
                "a, binary (5006-5014)\n",
            ),
        ] {
            assert_eq!(names(patch), [want]);
        }
        assert_eq!(moved("a.rs", "b/a.rs"), "a.rs => b/a.rs");
        assert_eq!(moved("src/a/x.rs", "src/b/c/x.rs"), "src/{a => b/c}/x.rs");
        assert_eq!(moved("src/a.rs", "src/b.rs"), "src/{a.rs => b.rs}");
    }

    #[test]
    fn a_merge_that_stopped_says_so() {
        let conflict = "diff --cc package-lock.json\nindex 1,2..0\n--- a/package-lock.json\n+++ b/package-lock.json\n@@@ -1,4 -1,3 +1,7 @@@\n  {\n++<<<<<<< HEAD\n +  \"a\": 1\n++=======\n+   \"a\": 2\n++>>>>>>> other\n- -  \"z\": 0,\n  }\n";
        // Two columns of signs: what either side has added counts.
        assert_eq!(names(conflict), ["package-lock.json +5 -1, in conflict (5006-5018)\n"]);
    }

    #[test]
    fn what_stands_between_the_files_of_a_log_is_always_shown() {
        // `git log -p --oneline`: a commit that ends with a changed picture or mode.
        let text: String = (0..12)
            .map(|n| {
                format!(
                    "76be3{n:02} Step {n} of the work\n{}diff --git a/i{n}.png b/i{n}.png\nindex 1..2 100644\nBinary files a/i{n}.png and b/i{n}.png differ\n",
                    file_patch(&format!("src/part_{n}.rs"), 200)
                )
            })
            .collect();
        let short = patch(&text, 0).unwrap();
        for n in 0..12 {
            assert!(
                short.text.contains(&format!("76be3{n:02} Step {n} of the work\n")),
                "{n}: {}",
                short.text
            );
        }
        // The signature of `git format-patch` is no removed line.
        let mail = file_patch("src/a.rs", 3) + "-- \n2.50.1\n";
        let lines: Vec<&str> = mail.split('\n').collect();
        assert!(matches!(&parts(&lines).unwrap()[..], [Part::File(f), Part::Text(_)] if f.size(0) == (3, 0)));
    }

    #[test]
    fn a_change_of_line_ends_stays_visible() {
        let text = format!(
            "{}diff --git a/x.ini b/x.ini\nindex 1..2 100644\n--- a/x.ini\n+++ b/x.ini\n@@ -1,2 +1,2 @@\n-a=1\r\n-b=2\r\n+a=1\n+b=2\n",
            file_patch("Cargo.lock", 60)
        );
        let short = patch(&text, 0).unwrap();
        assert!(
            short.text.contains("@@ -1,2 +1,2 @@\n-a=1\r\n-b=2\r\n+a=1\n+b=2\n"),
            "{}",
            short.text
        );
    }

    #[test]
    fn only_a_comment_at_the_top_says_a_file_is_generated() {
        let with = |first: &str| {
            let mut lines = vec![first.to_string()];
            lines.extend((1..60).map(|n| format!("line {n} of it")));
            let body: String = lines.iter().map(|l| format!("+{l}\n")).collect();
            format!("diff --git a/x.go b/x.go\nnew file mode 100644\nindex 0..2\n--- /dev/null\n+++ b/x.go\n@@ -0,0 +1,60 @@\n{body}")
        };
        for mark in [
            "// Code generated by mockgen. DO NOT EDIT.",
            "/* @generated */",
            "# This file is automatically @generated by a tool.",
        ] {
            let short = patch(&with(mark), 0).unwrap_or_else(|| panic!("{mark}"));
            assert_eq!(short.text, "x.go +60 -0, new, a generated file (1-66)\n", "{mark}");
        }
        for other in [
            "const header = \"// Code generated by gen; DO NOT EDIT.\"",
            "\"\"\"Checks that files marked @generated are left alone.\"\"\"",
            "// Looks for @generated in a file.",
        ] {
            assert_eq!(patch(&with(other), 0), None, "{other}");
        }
        // Far from the top.
        let late = with("package x")
            .replace("@@ -0,0 +1,60 @@", "@@ -300,0 +301,60 @@")
            .replace("+line 1 of it", "+// @generated");
        assert_eq!(patch(&late, 0), None);
    }

    #[test]
    fn a_large_new_file_shows_its_first_lines() {
        let text = file_patch("src/huge.rs", 5000);
        let short = patch(&text, 0).unwrap();
        assert!(
            short.text.starts_with("diff --git a/src/huge.rs b/src/huge.rs\n"),
            "{}",
            &short.text[..200]
        );
        let shown = short.text.lines().filter(|l| l.starts_with("+line ")).count();
        assert!(shown > 500, "{shown}");
        let last = short.text.lines().last().unwrap();
        assert_eq!(
            last,
            format!("the rest of src/huge.rs +{} -0 ({}-5005)", 5000 - shown, shown + 6)
        );
        assert!(
            short.what.starts_with("patches of 1 of 1 files, one of them in part, "),
            "{}",
            short.what
        );
    }

    #[test]
    fn a_log_with_patches_is_not_a_list_of_commits() {
        let text = commit(1, "Ada", "") + "\n" + &file_patch("a.rs", 2);
        assert_eq!(log(&text), None);
    }

    #[test]
    fn one_file_too_large_keeps_its_first_hunks() {
        let mut text = String::from("diff --git a/x.rs b/x.rs\nindex 1..2 100644\n--- a/x.rs\n+++ b/x.rs\n");
        for h in 0..40 {
            text.push_str(&format!("@@ -{h}00,0 +{h}00,60 @@\n"));
            for n in 0..60 {
                text.push_str(&format!("+line {n} of hunk {h} of the change\n"));
            }
        }
        let short = patch(&text, 0).unwrap();
        assert!(short.text.starts_with("diff --git a/x.rs b/x.rs\n"), "{}", short.text);
        assert!(short.text.contains("line 59 of hunk 3 "));
        let last = short.text.lines().last().unwrap();
        let shown = short.text.lines().filter(|l| l.starts_with("+line ")).count();
        assert_eq!(shown % 60, 0, "whole hunks");
        assert!(
            last.starts_with(&format!("the rest of x.rs +{} -0 (", 2400 - shown)) && last.ends_with("-2444)"),
            "{last}"
        );
        assert!(count(&short.text) <= PATCH_TOKENS + 60);
    }

    #[test]
    fn very_many_files_are_all_named_within_what_codex_shows() {
        let text: String = (0..150)
            .map(|n| file_patch(&format!("src/part_{n}/some_name.rs"), 30 + n))
            .collect();
        let short = patch(&text, 0).unwrap();
        assert!(count(&short.text) <= PATCH_TOKENS + 50, "{}", count(&short.text));
        for n in 0..150 {
            assert!(short.text.contains(&format!("src/part_{n}/some_name.rs")), "{n}");
        }
    }

    #[test]
    fn commits_between_patches_stay() {
        let text = commit(1, "Ada", "")
            + "\n"
            + &file_patch("Cargo.lock", 60)
            + "\n"
            + &commit(2, "Ada", "")
            + &file_patch("a.rs", 2);
        let short = patch(&text, 0).unwrap();
        assert!(
            short.text.contains("    Subject 1\n") && short.text.contains("    Subject 2\n"),
            "{}",
            short.text
        );
        assert!(
            short.text.contains("Cargo.lock +60 -0, a lock file ("),
            "{}",
            short.text
        );
        assert!(short.text.ends_with(&file_patch("a.rs", 2)), "{}", short.text);
    }

    #[test]
    fn stat_loses_only_its_bars() {
        let text: String = (0..25)
            .map(|n| format!(" src/file_{n}.rs | {} ++++++++++-----\n", n + 1))
            .collect::<String>()
            + " 25 files changed, 300 insertions(+), 25 deletions(-)\n";
        let short = stat(&text).unwrap();
        assert!(short.text.starts_with(" src/file_0.rs | 1\n"), "{}", short.text);
        assert!(short
            .text
            .ends_with(" 25 files changed, 300 insertions(+), 25 deletions(-)\n"));
        assert_eq!(stat(" a | 2 ++\n"), None);
    }
}
