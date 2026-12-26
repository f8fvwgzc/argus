//! What the comment of a definition says: the line that is shown, and the words of
//! the rest, which the definition is only found by. A problem is described in the
//! words of a comment more often than in the words of a name.

use argus_core::split_words;
use argus_core::words::is_function_word;
use std::collections::HashSet;

/// Words kept of one comment. With more of them nothing more was found, and the
/// words of a long text would count for more than the names.
const MOST_WORDS: usize = 80;
/// Shorter words are not searched for.
const SHORTEST: usize = 3;

/// A comment above a definition, or a docstring in it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct Doc {
    /// Its first line that says something.
    pub line: String,
    /// The words of all of it that are not in that line, each once.
    pub prose: String,
}

impl Doc {
    /// `lines` is the whole comment without its marks.
    pub fn new<S: AsRef<str>>(line: String, lines: impl IntoIterator<Item = S>) -> Doc {
        let prose = prose(&line, lines);
        Doc { line, prose }
    }
}

/// Headings of the parts of a docstring that list what a signature says too.
const LISTS: [&str; 16] = [
    "args",
    "arguments",
    "parameters",
    "params",
    "keyword args",
    "keyword arguments",
    "returns",
    "return",
    "yields",
    "raises",
    "throws",
    "attributes",
    "example",
    "examples",
    "usage",
    "see also",
];

fn prose<S: AsRef<str>>(shown: &str, lines: impl IntoIterator<Item = S>) -> String {
    let mut known: HashSet<String> = split_words(shown).into_iter().collect();
    let mut out: Vec<String> = Vec::new();
    let mut in_code = false;
    for line in lines {
        let line = line.as_ref().trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            in_code = !in_code;
            continue;
        }
        if in_code || is_tag(line) {
            continue;
        }
        if is_licence(line) {
            return String::new();
        }
        let heading = line.trim_start_matches('#').trim().trim_end_matches(':').to_lowercase();
        if LISTS.contains(&heading.as_str()) {
            break;
        }
        for word in split_words(line) {
            if word.len() < SHORTEST || is_function_word(&word) || !known.insert(word.clone()) {
                continue;
            }
            out.push(word);
            if out.len() == MOST_WORDS {
                return out.join(" ");
            }
        }
    }
    out.join(" ")
}

/// `@param name`, `:returns:`, `>>> call()`, `\param`.
fn is_tag(line: &str) -> bool {
    ["@", ":", ">>>", "\\"].iter().any(|mark| line.starts_with(mark))
}

fn is_licence(line: &str) -> bool {
    let line = line.to_lowercase();
    ["copyright", "spdx-license", "licensed under", "all rights reserved"]
        .iter()
        .any(|said| line.contains(said))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(text: &str) -> String {
        let mut lines = text.lines();
        let line = lines.next().unwrap_or_default().to_string();
        Doc::new(line, text.lines()).prose
    }

    #[test]
    fn the_words_behind_the_first_line_are_kept_once() {
        assert_eq!(
            of("The days a book is overdue.\nNobody pays a late fee for the days\nthat a `renewalPeriod` has covered, so a fee is 0."),
            "nobody pays late fee renewal period covered"
        );
        assert_eq!(of("Adds the tax."), "");
        assert_eq!(of(""), "");
    }

    #[test]
    fn tags_code_and_lists_of_parameters_are_left_out() {
        let doc = "Sends it.\nTries twice.\n@param secret the key\n:returns: nothing\n```\nsend(payload)\n```\nGives up quietly.\n\nArgs:\n    target: where it goes";
        assert_eq!(of(doc), "tries twice gives quietly");
        assert_eq!(
            of("Sends it.\n# Errors\nWhen offline.\n# Examples\nsend()"),
            "errors offline"
        );
    }

    #[test]
    fn a_licence_is_no_comment_on_the_code_and_a_long_text_is_cut() {
        assert_eq!(of("Library\nCopyright 2020 Somebody\nredistribution"), "");
        let long: Vec<String> = (0..200).map(|i| format!("word{}", "x".repeat(i))).collect();
        assert_eq!(of(&format!("First\n{}", long.join(" "))).split(' ').count(), MOST_WORDS);
    }
}
