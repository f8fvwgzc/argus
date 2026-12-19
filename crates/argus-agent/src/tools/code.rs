//! The tools that read the two versions of the code.

use super::{Answer, Args, Bench};
use crate::git::{clean_path, Change, DiffLine, Entry};
use crate::review::Mark;
use crate::text::{one_line, page, plural, PAGE_BYTES};
use anyhow::{bail, Result};
use std::collections::BTreeMap;

/// Files that make their folder a package of its own.
const MANIFESTS: [&str; 7] = [
    "Cargo.toml",
    "package.json",
    "pyproject.toml",
    "go.mod",
    "pom.xml",
    "build.gradle",
    "build.gradle.kts",
];
/// Lines of context around a change.
const CONTEXT: usize = 5;
/// Commits `history` lists, and lines it blames.
const HISTORY: usize = 15;
const MAX_BLAME: usize = 300;

/// The folders with a manifest, and which one they have.
fn packages(paths: &[String]) -> BTreeMap<String, String> {
    let mut found = BTreeMap::new();
    for path in paths {
        let (folder, name) = path.rsplit_once('/').unwrap_or(("", path));
        if MANIFESTS.contains(&name) || name.ends_with(".csproj") {
            found.entry(folder.to_string()).or_insert_with(|| name.to_string());
        }
    }
    found
}

/// The service or package of a path: the nearest folder above it with a
/// manifest, else its first folder, which is how the code graph names
/// services.
fn package_of(path: &str, packages: &BTreeMap<String, String>) -> String {
    let mut folder = path;
    while let Some((parent, _)) = folder.rsplit_once('/') {
        if let Some(manifest) = packages.get(parent) {
            return format!("{parent} ({manifest})");
        }
        folder = parent;
    }
    if let Some(manifest) = packages.get("") {
        return format!("top of the repository ({manifest})");
    }
    match path.split_once('/') {
        Some((first, _)) => first.to_string(),
        None => "top of the repository".to_string(),
    }
}

/// True for a path that looks like a test.
fn is_test(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let name = lower.rsplit('/').next().unwrap_or(&lower);
    let folder = |f: &str| ["test", "tests", "__tests__", "spec", "specs", "e2e"].contains(&f);
    lower.split('/').rev().skip(1).any(folder)
        || name.starts_with("test_")
        || ["_test.", ".test.", ".spec.", "_spec.", "tests."]
            .iter()
            .any(|m| name.contains(m))
}

/// `M src/a.rs +10 -2`, with what is special about it.
fn change_line(change: &Change) -> String {
    let name = match &change.old_path {
        Some(old) => format!("{old} -> {}", change.path),
        None => change.path.clone(),
    };
    let mut notes = Vec::new();
    if change.binary {
        notes.push("binary");
    }
    if change.generated {
        notes.push("generated");
    }
    if is_test(&change.path) {
        notes.push("test");
    }
    let notes = match notes.as_slice() {
        [] => String::new(),
        notes => format!("  [{}]", notes.join(", ")),
    };
    format!(
        "{} {name}  +{} -{}{notes}",
        change.status, change.additions, change.deletions
    )
}

/// The changed files by package, from the file number `from` on. Returns the
/// list and Argus's note about what is left out.
pub(crate) fn changes_text(bench: &Bench, from: usize) -> Result<(String, String)> {
    let packages = packages(&bench.repo.paths(&bench.scope.head)?);
    let mut groups: BTreeMap<String, Vec<&Change>> = BTreeMap::new();
    for change in &bench.changes {
        groups
            .entry(package_of(&change.path, &packages))
            .or_default()
            .push(change);
    }
    let total = bench.changes.len();
    let mut text = String::new();
    let mut number = 0;
    for (name, changes) in &groups {
        let added: i64 = changes.iter().map(|c| c.additions).sum();
        let removed: i64 = changes.iter().map(|c| c.deletions).sum();
        let mut titled = false;
        for change in changes {
            number += 1;
            if number < from {
                continue;
            }
            if text.len() > PAGE_BYTES {
                let note = format!(
                    "{} of {total} files shown; call list_changes with from_file {number} for the rest.",
                    number - from
                );
                return Ok((text, note));
            }
            if !titled {
                let files = plural(changes.len(), "file");
                text.push_str(&format!("## {name}: {files}, +{added} -{removed}\n"));
                titled = true;
            }
            text.push_str(&change_line(change));
            text.push('\n');
        }
    }
    let note = format!("{} in {}.", plural(total, "file"), plural(groups.len(), "package"));
    Ok((text, note))
}

pub(super) fn list_changes(bench: &Bench, args: &Args) -> Result<Answer> {
    let (text, note) = changes_text(bench, args.number("from_file")?.unwrap_or(1).max(1))?;
    Ok(bench.data("changed files", &text, &note))
}

fn diff_line(line: &DiffLine) -> String {
    match line {
        DiffLine::Hunk(header) => header.clone(),
        DiffLine::Added(n, text) => format!("+{n}|{text}"),
        DiffLine::Removed(n, text) => format!("-{n}|{text}"),
        DiffLine::Same(_, n, text) => format!(" {n}|{text}"),
    }
}

pub(super) fn read_diff(bench: &Bench, args: &Args) -> Result<Answer> {
    let paths = args.texts("paths");
    if paths.is_empty() {
        bail!("`paths` is missing: name one or more changed files");
    }
    let from = args.number("from_line")?;
    if from.is_some() && paths.len() > 1 {
        bail!("`from_line` goes with one path");
    }
    let mut body = String::new();
    let mut notes = Vec::new();
    let mut marks = Vec::new();
    for path in paths {
        let path = clean_path(&path)?;
        let Some(change) = bench
            .changes
            .iter()
            .find(|c| c.path == path || c.old_path.as_deref() == Some(path.as_str()))
        else {
            notes.push(format!("{path} is not a changed file; read_file shows it."));
            continue;
        };
        let room = PAGE_BYTES.saturating_sub(body.len());
        if room < 400 {
            notes.push(format!("No room was left for {path}; ask for it again."));
            continue;
        }
        body.push_str(&format!("## {}\n", change_line(change)));
        if change.binary {
            body.push_str("A binary file: it has no text to show.\n");
        }
        let lines: Vec<String> = bench
            .repo
            .diff(&bench.scope.base, &bench.scope.head, change, CONTEXT)?
            .iter()
            .map(diff_line)
            .collect();
        if lines.is_empty() && !change.binary {
            body.push_str("No line changed: only its name or its mode.\n");
        }
        let shown = page(&lines, from.unwrap_or(1), room);
        body.push_str(&shown.text);
        if shown.last < shown.total {
            notes.push(format!(
                "{path}: lines {}-{} of {} of its diff are shown; call read_diff with from_line {} for the rest.",
                shown.first,
                shown.last,
                shown.total,
                shown.last + 1
            ));
        }
        marks.push(Mark::Diff {
            path: change.path.clone(),
            first: shown.first,
            last: shown.last,
            total: shown.total,
        });
        marks.extend(change.old_path.clone().map(Mark::Opened));
    }
    if body.is_empty() {
        return Ok(Answer::plain(notes.join("\n")));
    }
    let mut answer = bench.data("diff", &body, &notes.join("\n"));
    answer.marks = marks;
    Ok(answer)
}

pub(super) fn read_file(bench: &Bench, args: &Args) -> Result<Answer> {
    let path = clean_path(&args.text("path")?)?;
    let (tree, side) = bench.version(args)?;
    let text = match bench.repo.entry(tree, &path)? {
        Some(Entry::Text(text)) => text,
        Some(Entry::Binary(size)) => return Ok(Answer::plain(format!("{path} is a binary file of {size} bytes."))),
        Some(Entry::TooLarge(size)) => {
            return Ok(Answer::plain(format!(
                "{path} has {size} bytes, too many to read; search_code finds lines in it."
            )))
        }
        Some(Entry::Link(to)) => {
            let note = "It is a symbolic link; links are not followed.";
            return Ok(bench.data(&format!("target of the link {path}"), &to, note));
        }
        Some(Entry::Submodule(commit)) => {
            return Ok(Answer::plain(format!("{path} is a submodule at commit {commit}.")));
        }
        Some(Entry::Folder) => bail!("{path} is a folder; search_code looks inside one"),
        None => bail!("{path} is not in the {side} version"),
    };
    let lines: Vec<String> = text
        .lines()
        .enumerate()
        .map(|(i, l)| format!("{}|{l}", i + 1))
        .collect();
    let from = args.number("start_line")?.unwrap_or(1).max(1);
    let to = args.number("end_line")?.unwrap_or(lines.len()).min(lines.len());
    if from > lines.len() && !lines.is_empty() {
        bail!("{path} has {} in the {side} version", plural(lines.len(), "line"));
    }
    if to < from && !lines.is_empty() {
        bail!("`end_line` is before `start_line`");
    }
    let shown = page(&lines[..to], from, PAGE_BYTES);
    let mut note = if lines.is_empty() {
        "The file is empty.".to_string()
    } else {
        format!("Lines {}-{} of {}.", shown.first, shown.last, lines.len())
    };
    if shown.last < to {
        note.push_str(&format!(
            " Call read_file with start_line {} for the rest.",
            shown.last + 1
        ));
    }
    let mut answer = bench
        .data(&format!("{path} at {side}"), &shown.text, &note)
        .marked(Mark::Opened(path.clone()))
        .marked(Mark::Looked);
    let whole = shown.first == 1 && shown.last == lines.len();
    let only_side = bench
        .changes
        .iter()
        .any(|c| c.path == path && ((c.status == 'A' && side == "head") || (c.status == 'D' && side == "base")));
    if whole && only_side {
        answer = answer.marked(Mark::Whole(path));
    }
    Ok(answer)
}

pub(super) fn search_code(bench: &Bench, args: &Args) -> Result<Answer> {
    let pattern = args.text("pattern")?;
    if pattern.len() > 500 || pattern.chars().any(|c| c.is_control() && c != '\t') {
        bail!("`pattern` must be one line of at most 500 characters");
    }
    let (tree, side) = bench.version(args)?;
    let path = args.maybe_text("path").map(|p| clean_path(&p)).transpose()?;
    let found = bench.repo.grep(
        tree,
        &pattern,
        args.flag("regex"),
        args.flag("ignore_case"),
        path.as_deref(),
    )?;
    if found.is_empty() {
        let text = format!("No line of the {side} version matches.");
        return Ok(Answer::plain(text).marked(Mark::Looked));
    }
    let shown = page(&found, 1, PAGE_BYTES / 2);
    let mut note = format!("{} in the {side} version.", plural(found.len(), "matching line"));
    if shown.last < shown.total {
        note.push_str(&format!(
            " The first {} are shown; search in a folder (`path`) or for a longer text to see others.",
            shown.last
        ));
    }
    let source = format!("lines that match {}", one_line(&pattern, 80));
    Ok(bench.data(&source, &shown.text, &note).marked(Mark::Looked))
}

pub(super) fn history(bench: &Bench, args: &Args) -> Result<Answer> {
    let path = clean_path(&args.text("path")?)?;
    bench.has_versions()?;
    let commit = &bench.scope.head_commit;
    let commits = bench.repo.log(commit, Some(&path), HISTORY)?;
    if commits.is_empty() {
        return Ok(Answer::plain(format!("No commit up to the head version has {path}.")));
    }
    let mut body = String::from("## Last commits\n");
    for c in &commits {
        body.push_str(&format!(
            "{} {} {}: {}\n",
            short(&c.sha),
            argus_memory::date(c.at),
            one_line(&c.author, 40),
            one_line(&c.subject, 200)
        ));
    }
    if let Some(from) = args.number("start_line")? {
        let to = args.number("end_line")?.unwrap_or(from).clamp(from, from + MAX_BLAME);
        body.push_str("## Who last changed the lines\n");
        for b in bench.repo.blame(commit, &path, from.max(1), to)? {
            body.push_str(&format!(
                "{}-{}: {} {} {}: {}\n",
                b.first,
                b.last,
                short(&b.sha),
                argus_memory::date(b.at),
                one_line(&b.author, 40),
                one_line(&b.subject, 200)
            ));
        }
    }
    let note = match bench.scope.uncommitted {
        0 => "",
        _ => "Uncommitted changes have no history; the line numbers are those of the last commit.",
    };
    let page = page(&body.lines().collect::<Vec<_>>(), 1, PAGE_BYTES);
    Ok(bench
        .data(&format!("history of {path}"), &page.text, note)
        .marked(Mark::Looked))
}

pub(super) fn short(sha: &str) -> &str {
    sha.get(..10).unwrap_or(sha)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_belong_to_the_nearest_package() {
        let paths: Vec<String> = [
            "Cargo.toml",
            "services/orders/package.json",
            "services/billing/Billing.csproj",
            "services/orders/src/a.ts",
        ]
        .map(String::from)
        .to_vec();
        let found = packages(&paths);
        assert_eq!(
            package_of("services/orders/src/a.ts", &found),
            "services/orders (package.json)"
        );
        assert_eq!(
            package_of("services/billing/x.cs", &found),
            "services/billing (Billing.csproj)"
        );
        assert_eq!(package_of("src/main.rs", &found), "top of the repository (Cargo.toml)");
        let none = BTreeMap::new();
        assert_eq!(package_of("web/src/a.ts", &none), "web");
        assert_eq!(package_of("README.md", &none), "top of the repository");
    }

    #[test]
    fn tests_are_told_by_their_path() {
        for yes in [
            "tests/a.rs",
            "src/a.test.ts",
            "pkg/a_test.go",
            "test_a.py",
            "src/__tests__/a.js",
        ] {
            assert!(is_test(yes), "{yes}");
        }
        for no in ["src/a.rs", "src/latest.rs", "contest/a.py"] {
            assert!(!is_test(no), "{no}");
        }
    }
}
