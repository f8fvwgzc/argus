//! The report for a person.

use super::{Apart, Asked, Differences, Level, Pair, Report};
use crate::names::display_name;
use argus_core::NodeRec;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

/// Pairs that are listed, before only their number is given.
const SHOWN: usize = 60;
/// From this many equal functions on, two files are one line.
const COPIED_FILE: usize = 3;

/// The same report gives the same text.
pub fn render(report: &Report, asked: &Asked) -> String {
    let mut out = String::new();
    let copied = copied_files(report);
    let lines: Vec<String> = copied
        .iter()
        .map(|((new, old), n)| format!("{new} repeats {old}: {n} functions have the same code"))
        .chain(report.pairs.iter().filter(|p| !is_in(&copied, p)).map(line))
        .collect();
    for text in lines.iter().take(SHOWN) {
        let _ = writeln!(out, "{text}");
    }
    if lines.len() > SHOWN {
        let _ = writeln!(out, "... and {} more. `--json` has all of them.", lines.len() - SHOWN);
    }
    if !lines.is_empty() {
        out.push('\n');
    }
    out.push_str(&compared(report, asked));
    out
}

type Files<'a> = (&'a str, &'a str);

/// Two files with many equal functions, and how many.
fn copied_files(report: &Report) -> BTreeMap<Files<'_>, usize> {
    let mut files: BTreeMap<Files, BTreeSet<&str>> = BTreeMap::new();
    for p in report.pairs.iter().filter(|p| p.level == Level::Same) {
        let key = (p.same.new.file_path.as_str(), p.same.old.file_path.as_str());
        files.entry(key).or_default().insert(&p.same.new.id);
    }
    let many = files.into_iter().filter(|(_, f)| f.len() >= COPIED_FILE);
    many.map(|(files, f)| (files, f.len())).collect()
}

fn is_in(copied: &BTreeMap<Files, usize>, p: &Pair) -> bool {
    let files = (p.same.new.file_path.as_str(), p.same.old.file_path.as_str());
    p.level == Level::Same && copied.contains_key(&files)
}

fn place(n: &NodeRec) -> String {
    format!("{} ({}:{}-{})", display_name(n), n.file_path, n.start_line, n.end_line)
}

fn line(p: &Pair) -> String {
    let s = &p.same;
    // Only the uses that are certain are counted as such; those found by the
    // name alone are said apart.
    let mut about = vec![match (s.old_used_by_files, s.old_perhaps_used_by_files) {
        (0, 0) => "no other file is known to use it".to_string(),
        (0, n) => format!("no other file surely uses it, {} perhaps", counted(n, "file")),
        (1, 0) => "used by 1 other file".to_string(),
        (n, 0) => format!("used by {n} other files"),
        (n, more) => format!("used by {}, perhaps by {more} more", counted(n, "other file")),
    }];
    about.extend(s.apart.map(|apart| {
        match apart {
            Apart::OwnFile => "the old one is private to its file",
            Apart::OwnFolder => "the old one is only for the files of its folder",
            Apart::NeedsObject => "the old one is a method that needs an object of its class",
            Apart::InProgram => "the old one is in a program of its own, which nothing imports",
            Apart::OtherPackage => "the old one is in another package, which the package of the new one depends on",
        }
        .to_string()
    }));
    let says = match p.level {
        Level::Same => "has the same code as".to_string(),
        Level::Nearly => format!("is nearly the same as, likeness {:.2},", s.likeness),
    };
    let differ = differ(&p.differences);
    format!(
        "{} {says} {}, {}{differ}",
        place(&s.new),
        place(&s.old),
        about.join(", ")
    )
}

fn differ(d: &Differences) -> String {
    let side = |s: &str| {
        if s.is_empty() {
            "nothing".to_string()
        } else {
            format!("`{s}`")
        }
    };
    let mut parts: Vec<String> = d
        .differ_in
        .iter()
        .map(|d| match d.new == d.old {
            // `a - b` after `(a, b)` and after `(b, a)`.
            true => format!("{}, which is another variable there", side(&d.new)),
            false => format!("{} / {}", side(&d.new), side(&d.old)),
        })
        .collect();
    let more = d.places.saturating_sub(d.differ_in.len());
    if more > 0 {
        parts.push(counted(more, "more place"));
    }
    if let Some(t) = &d.types {
        parts.push(format!(
            "the types in the signature: {} / {}",
            side(&t.new),
            side(&t.old)
        ));
    }
    match parts.is_empty() {
        true => String::new(),
        false => format!("\n    they differ in: {}", parts.join("; ")),
    }
}

fn counted(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}

fn compared(report: &Report, asked: &Asked) -> String {
    let mut out = String::new();
    let of = match asked {
        Asked::Changed => "changed since the last commit",
        Asked::Under(_) => "under the path",
        Asked::All => "of the repository",
    };
    if report.files == 0 {
        return format!("No file with code is {of}.\n");
    }
    let found = match report.pairs.len() {
        0 => "No repeated code was found".to_string(),
        n => format!("{} found", counted(n, "pair")),
    };
    let others = match asked {
        Asked::All => "each other".to_string(),
        _ => format!("{} of the other files", counted(report.compared_with, "function")),
    };
    let _ = writeln!(
        out,
        "{found}. Compared: {} in {} {of}, with {others} in the same language.",
        counted(report.functions, "function"),
        counted(report.files, "file"),
    );
    let mut not: Vec<String> = Vec::new();
    if report.too_small > 0 {
        not.push(format!("{} too short to compare", report.too_small));
    }
    if report.unread > 0 {
        not.push(format!("{} that could not be read", report.unread));
    }
    let of = |one: bool| report.left_out.iter().filter(move |(why, _)| why.is_of_one() == one);
    not.extend(of(true).map(|(why, n)| format!("{n} {}", why.words())));
    if !not.is_empty() {
        let _ = writeln!(out, "Functions not compared: {}.", not.join(", "));
    }
    let pairs: Vec<String> = of(false).map(|(why, n)| format!("{n} {}", why.words())).collect();
    if !pairs.is_empty() {
        let _ = writeln!(out, "Pairs that look alike and are not listed: {}.", pairs.join(", "));
    }
    out.push_str(
        "This finds copies, also with other names for the variables. A function that does the same in other words is \
         not found. Two that are alike can be meant to change apart.\n",
    );
    out
}
