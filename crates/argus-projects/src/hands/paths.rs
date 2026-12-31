//! What an agent of somebody else may name: paths and patterns, as text.

use crate::commit::{guides_agents, looks_secret};
use argus_core::secrets::is_unseen;
use icu_normalizer::ComposingNormalizerBorrowed;
use regex::{Regex, RegexBuilder};

/// Bytes of a path and of one name in it. A longer one cannot be sent to the others.
const MAX_PATH: usize = 1_000;
const MAX_NAME: usize = 255;
/// Characters of a pattern for lines, and of one for the names of files.
const MAX_PATTERN: usize = 500;
const MAX_NAMES: usize = 200;
/// Bytes that a pattern may take when it is made ready. How long a search can take grows with it.
const PATTERN_ROOM: usize = 4 << 20;

/// The name under which a Mac finds the file: capitals and the way an accent is written make no
/// difference, and neither do a few letters that have the same capital (`s` has two).
pub(super) fn folded(name: &str) -> String {
    if name.is_ascii() {
        return name.to_ascii_lowercase();
    }
    let nfc = ComposingNormalizerBorrowed::new_nfc();
    let small = nfc.normalize(name).to_lowercase();
    nfc.normalize(&small.to_uppercase().to_lowercase()).into_owned()
}

/// Whether two names differ in the way an accent is written and in nothing else.
pub(super) fn is_same_text(a: &str, b: &str) -> bool {
    let nfc = ComposingNormalizerBorrowed::new_nfc();
    a == b || nfc.normalize(a) == nfc.normalize(b)
}

/// A path in an answer: short, and on one line.
pub(super) fn shown(path: &str) -> String {
    let path: String = path
        .chars()
        .map(|c| if c.is_control() || is_unseen(c) { '?' } else { c })
        .collect();
    crate::util::cut_middle(&path, 200).replace('\n', "")
}

/// Whether some system takes `name` for the folder of a repository's own.
fn is_git(name: &str) -> bool {
    let name: String = name.chars().filter(|c| !is_unseen(*c)).collect();
    let name = folded(name.split(':').next().unwrap_or_default());
    let name = name.trim_end_matches(['.', ' ']);
    name == ".git"
        || name
            .strip_prefix("git~")
            .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
}

/// The path below the top folder that `given` names, with `/` between its names; `""` for the
/// top folder itself. An error for everything that could lead out of it.
pub(super) fn path(given: &str) -> Result<String, String> {
    const FROM_TOP: &str = "Give a path from the top folder of the repository, for example src/app.ts.";
    if given.contains('\\') {
        return Err(format!("Use / between the names of a path. {FROM_TOP}"));
    }
    if given.starts_with('/') || given == "~" || given.starts_with("~/") {
        return Err(format!("A full path cannot be used here. {FROM_TOP}"));
    }
    if given.chars().any(char::is_control) {
        return Err(format!(
            "This path has a line break or another control sign in it. {FROM_TOP}"
        ));
    }
    let mut names = Vec::new();
    for name in given.split('/').filter(|name| !matches!(*name, "" | ".")) {
        if name == ".." {
            return Err(format!("`..` cannot be used in a path here. {FROM_TOP}"));
        }
        if is_git(name) {
            return Err("The folder .git cannot be read or changed here. show_changes says what is changed.".into());
        }
        if name.len() > MAX_NAME {
            return Err("A name in this path is too long.".into());
        }
        names.push(name);
    }
    let path = names.join("/");
    match path.len() > MAX_PATH {
        true => Err("This path is too long.".into()),
        false => Ok(path),
    }
}

/// An error when no file may be made, changed or deleted under this name.
pub(super) fn may_change(path: &str) -> Result<(), String> {
    if looks_secret(path) {
        return Err(format!(
            "A file with a name like {} often holds passwords or keys, so it cannot be changed here. Ask a person \
             who has the repository.",
            shown(path)
        ));
    }
    if guides_agents(path) || guides_agents(&folded(path)) {
        return Err(format!(
            "{} says how agents work here, and only a person changes that. Leave it as it is.",
            shown(path)
        ));
    }
    Ok(())
}

/// The same for a name that is not there yet.
pub(super) fn may_make(path: &str) -> Result<(), String> {
    if path.chars().any(is_unseen) {
        return Err("This path has a sign in it that nobody sees. Write the name without it.".into());
    }
    let plain: String = path.chars().filter(|c| !is_unseen(*c)).collect();
    may_change(&plain)
}

/// A pattern for lines. It is matched in a time that grows only with the text, whatever it says.
pub(super) fn lines_with(text: &str, regex: bool, ignore_case: bool) -> Result<Regex, String> {
    if text.is_empty() {
        return Err("Say in `text` what to look for.".into());
    }
    if text.contains(['\n', '\r']) {
        return Err("`text` is looked for in one line at a time. Search for one line of it.".into());
    }
    if text.chars().count() > MAX_PATTERN {
        return Err(format!(
            "`text` is too long. Search for a part of it, at most {MAX_PATTERN} characters."
        ));
    }
    let pattern = match regex {
        true => text.to_string(),
        false => regex::escape(text),
    };
    let built = RegexBuilder::new(&pattern)
        .case_insensitive(ignore_case)
        .multi_line(true)
        .crlf(true)
        .size_limit(PATTERN_ROOM)
        .dfa_size_limit(PATTERN_ROOM)
        .nest_limit(50)
        .build();
    built.map_err(|e| match e {
        regex::Error::CompiledTooBig(_) => "This pattern is too large. Use a shorter one with smaller counts.".into(),
        _ => {
            "This is not a pattern that can be used here. Look-around and back references are not known. Put \\ before \
              a sign that is meant as it is, or leave `regex` out to search for the text as it is."
                .into()
        }
    })
}

/// Which files a list or a search is about, by their paths.
pub(super) struct Names {
    is_like: Regex,
    /// The pattern has a folder in it. Else it is for the name of the file alone.
    whole: bool,
}

impl Names {
    /// `*.ts`, `src/**/test_*.py`, `*.{ts,tsx}`. A text without such a sign is a part of the path.
    pub(super) fn like(pattern: &str) -> Result<Names, String> {
        let pattern = pattern.trim_start_matches("./").trim_start_matches('/');
        if pattern.is_empty() || pattern.chars().count() > MAX_NAMES {
            return Err("Give in `match` a pattern for the names of files, for example *.ts.".into());
        }
        let is_part = !pattern.contains(['*', '?', '[', '{']);
        let expression = match is_part {
            true => regex::escape(pattern),
            false => format!("^(?:{})$", expression_of(pattern)?),
        };
        let built = RegexBuilder::new(&expression)
            .case_insensitive(true)
            .dot_matches_new_line(true)
            .size_limit(PATTERN_ROOM)
            .dfa_size_limit(PATTERN_ROOM)
            .nest_limit(50)
            .build();
        Ok(Names {
            is_like: built.map_err(|_| NO_PATTERN.to_string())?,
            whole: is_part || pattern.contains('/'),
        })
    }

    /// `below`: the folder that was asked for. A pattern can begin there as well.
    pub(super) fn has(&self, path: &str, below: &str) -> bool {
        if !self.whole {
            return self.is_like.is_match(path.rsplit('/').next().unwrap_or(path));
        }
        let rest = path.strip_prefix(below).and_then(|rest| rest.strip_prefix('/'));
        self.is_like.is_match(path) || rest.is_some_and(|rest| self.is_like.is_match(rest))
    }
}

const NO_PATTERN: &str =
    "This pattern in `match` cannot be used. Known are * and ? in a name, ** for folders, [ab] and \
                          {ts,tsx}, for example src/**/*.{ts,tsx}.";

/// The same as a regular expression.
fn expression_of(pattern: &str) -> Result<String, String> {
    let mut out = String::new();
    let mut open = 0;
    let mut signs = pattern.chars().peekable();
    while let Some(sign) = signs.next() {
        match sign {
            '*' if signs.next_if_eq(&'*').is_some() => match signs.next_if_eq(&'/') {
                Some(_) => out.push_str("(?:.*/)?"),
                None => out.push_str(".*"),
            },
            '*' => out.push_str("[^/]*"),
            '?' => out.push_str("[^/]"),
            '{' => {
                open += 1;
                out.push_str("(?:");
            }
            ',' if open > 0 => out.push('|'),
            '}' if open > 0 => {
                open -= 1;
                out.push(')');
            }
            '[' => {
                out.push('[');
                if signs.next_if(|c| matches!(c, '!' | '^')).is_some() {
                    out.push('^');
                }
                loop {
                    match signs.next() {
                        None => return Err(NO_PATTERN.into()),
                        Some(']') => break,
                        Some('-') => out.push('-'),
                        Some(c) => out.push_str(&regex::escape(&c.to_string())),
                    }
                }
                out.push(']');
            }
            sign => out.push_str(&regex::escape(&sign.to_string())),
        }
    }
    match open {
        0 => Ok(out),
        _ => Err(NO_PATTERN.into()),
    }
}
