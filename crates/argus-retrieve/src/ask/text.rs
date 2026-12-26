//! An answer as plain text, for a terminal.

use super::{count_of, number, Answer, Group, Guess, Row};
use crate::ontology::Certainty;
use std::fmt::Write;

/// The answer as lines of text: the headline, the groups with their certainty,
/// the notes, and what it was read from. Same answer, same bytes.
pub fn render_answer(answer: &Answer) -> String {
    let mut out = String::new();
    match answer {
        Answer::Refused(no) => {
            let _ = writeln!(out, "{}", no.reason);
            candidates(&mut out, "\nNames that are close:", &no.candidates);
            if !no.forms.is_empty() {
                out.push_str("\nQuestions that can be asked, for example:\n");
            }
            for q in &no.forms {
                let _ = writeln!(out, "  {q}");
            }
        }
        Answer::Given(found) => {
            let _ = writeln!(out, "{}", found.headline);
            for g in &found.groups {
                group(&mut out, g);
            }
            let title = if found.groups.is_empty() {
                "\nAsk again with --target and one of these ids:"
            } else {
                "\nOther meanings of the name (--target ID asks about one):"
            };
            candidates(&mut out, title, &found.candidates);
            if !found.notes.is_empty() {
                out.push_str("\nNotes\n");
                for n in &found.notes {
                    let _ = writeln!(out, "  {n}");
                }
            }
            let commit = &found.index.commit;
            let _ = writeln!(
                out,
                "\n{}; {}{}",
                if commit.is_empty() {
                    "not a git repository".to_string()
                } else {
                    format!("commit {}", commit.get(..12).unwrap_or(commit))
                },
                count_of(found.index.files, "file", "files"),
                match (found.index.fresh, found.index.another_version) {
                    (true, _) => "",
                    (false, true) => "; made by another version of Argus",
                    (false, false) => "; the files have changed since",
                }
            );
        }
    }
    out
}

fn group(out: &mut String, g: &Group) {
    let _ = writeln!(out, "\n{} ({})", g.title, g.certainty.word());
    // The title says why all of them are guesses, when that is one reason.
    let is_mixed = g.certainty == Certainty::Maybe && g.title.ends_with(&format!(", {}", Guess::Other.words()));
    for r in &g.rows {
        let why = match r.chain.as_slice() {
            [] | [_] if is_mixed => format!("  ({})", Guess::of_row(r).words()),
            _ => String::new(),
        };
        let _ = writeln!(out, "  {}{}{why}", r.text, place(r));
        // A step by step answer already has one row per step.
        if r.chain.len() > 1 && !r.text.starts_with(|c: char| c.is_ascii_digit()) {
            for s in &r.chain {
                let unsure = match s.certainty {
                    Certainty::Certain => String::new(),
                    Certainty::Maybe => format!("  ({})", s.guess.unwrap_or(Guess::Name).words()),
                    Certainty::Unknown => "  (not known)".to_string(),
                };
                let at = if s.line > 0 {
                    format!("{}:{}", s.path, s.line)
                } else {
                    s.path.clone()
                };
                let _ = writeln!(out, "      {}  {at}{unsure}", s.text);
            }
        }
    }
    if g.more > 0 {
        let _ = writeln!(out, "  and {} more", number(g.more));
    }
}

fn place(r: &Row) -> String {
    if r.path.is_empty() || r.text == r.path {
        String::new()
    } else if r.line > 0 {
        format!("  {}:{}", r.path, r.line)
    } else {
        format!("  {}", r.path)
    }
}

fn candidates(out: &mut String, title: &str, list: &[super::Candidate]) {
    if list.is_empty() {
        return;
    }
    let _ = writeln!(out, "{title}");
    for c in list {
        let place = match (c.path.as_str(), c.line) {
            ("", _) => String::new(),
            (p, 0) if p == c.name => String::new(),
            (p, 0) => format!("  {p}"),
            (p, line) => format!("  {p}:{line}"),
        };
        let _ = writeln!(out, "  {}  {} {}{place}", c.id, c.kind, c.name);
    }
}
