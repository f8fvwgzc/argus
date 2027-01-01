//! What the model asks for again though it has it: the same lines of a file, the same search.
//!
//! In a long turn models read a file again after every few steps. Each time the same text goes
//! into the conversation once more, and from then on into every request. So an answer that the
//! conversation has already is replaced by one line that says so. It is never wrong: the tool
//! did its work, and what it gave is compared with what the model was given. When the model
//! asks once more it gets the whole text, because then it does not find the first one.

use crate::input::Exchange;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

/// A shorter answer costs hardly more than the line that would stand for it.
const WORTH: usize = 600;
/// The tool whose answers are numbered lines of a file.
const READ: &str = "read_file";

#[derive(Debug, Default)]
pub(super) struct Again {
    /// What each call gave the last time, as a fingerprint.
    calls: HashMap<String, u64>,
    /// The lines of each file by their numbers, as fingerprints.
    lines: HashMap<String, HashMap<u32, u64>>,
    /// The calls that got the short answer last time.
    told: HashSet<String>,
}

fn fingerprint(text: &str) -> u64 {
    let hash = argus_core::content_hash(text.as_bytes());
    u64::from_str_radix(hash.get(..16).unwrap_or("0"), 16).unwrap_or(0)
}

/// The same for the same call, whatever the order of its arguments.
fn key(tool: &str, args: &Value) -> String {
    let sorted: BTreeMap<&String, &Value> = args.as_object().into_iter().flatten().collect();
    format!("{tool} {}", serde_json::to_string(&sorted).unwrap_or_default())
}

/// The file that a call reads, with its repository where the turn has several.
fn file(args: &Value) -> String {
    let text = |name: &str| args[name].as_str().unwrap_or("").trim_start_matches("./").to_string();
    format!("{}\n{}", text("repo"), text("path"))
}

/// The lines in an answer of [`READ`]: a number, a tab, the text.
fn numbered(output: &str) -> Vec<(u32, u64)> {
    let line = |line: &str| {
        let (number, text) = line.split_once('\t')?;
        Some((number.trim().parse().ok()?, fingerprint(text)))
    };
    output.lines().filter_map(line).collect()
}

impl Again {
    /// What is known from a conversation that goes on, without its `gone` oldest answers.
    pub(super) fn of(exchanges: &[Exchange], gone: usize) -> Again {
        let mut again = Again::default();
        for exchange in exchanges.iter().skip(gone) {
            again.note(&exchange.tool, &exchange.args, &exchange.output);
        }
        again
    }

    fn note(&mut self, tool: &str, args: &Value, output: &str) {
        if output.len() < WORTH {
            return;
        }
        self.calls.insert(key(tool, args), fingerprint(output));
        if tool == READ {
            self.lines.entry(file(args)).or_default().extend(numbered(output));
        }
    }

    /// What the model gets for this call, which gave `output`.
    pub(super) fn answer(&mut self, tool: &str, args: &Value, output: String) -> String {
        if output.len() < WORTH {
            return output;
        }
        let key = key(tool, args);
        let words = match self.has(tool, args, &key, &output) {
            // It was told so, and asks again.
            Some(_) if self.told.remove(&key) => None,
            words => words,
        };
        match words {
            Some(words) => {
                self.told.insert(key);
                words
            }
            None => {
                self.note(tool, args, &output);
                output
            }
        }
    }

    /// The line that stands for `output` when the conversation has all of it.
    fn has(&self, tool: &str, args: &Value, key: &str, output: &str) -> Option<String> {
        if tool == READ {
            let lines = numbered(output);
            let known = self.lines.get(&file(args))?;
            let (first, last) = (lines.first()?.0, lines.last()?.0);
            let all = lines.iter().all(|(number, text)| known.get(number) == Some(text));
            return all.then(|| {
                let path = args["path"].as_str().unwrap_or("this file");
                format!("[Argus] You have lines {first} to {last} of {path} above already, and they have not changed.")
            });
        }
        (self.calls.get(key) == Some(&fingerprint(output)))
            .then(|| "[Argus] The same call gave you the same answer above. Nothing in it has changed.".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn lines(from: usize, to: usize, text: &str) -> String {
        let rows: String = (from..=to)
            .map(|n| format!("{n}\t{text} {n} and some more words\n"))
            .collect();
        format!("src/a.rs, lines {from} to {to} of 400:\n{rows}")
    }

    fn read(from: usize, lines: usize) -> Value {
        json!({ "path": "src/a.rs", "from": from, "lines": lines })
    }

    #[test]
    fn lines_the_model_has_are_not_given_again() {
        let mut again = Again::default();
        let whole = lines(1, 100, "let x =");
        assert_eq!(again.answer(READ, &read(1, 100), whole.clone()), whole);
        // A part of them, asked for in another way.
        let part = again.answer(
            READ,
            &json!({ "lines": 40, "from": 20, "path": "./src/a.rs" }),
            lines(20, 59, "let x ="),
        );
        assert_eq!(
            part,
            "[Argus] You have lines 20 to 59 of ./src/a.rs above already, and they have not changed."
        );
        // Asked once more: then it does not find them.
        let args = json!({ "path": "./src/a.rs", "from": 20, "lines": 40 });
        assert_eq!(
            again.answer(READ, &args, lines(20, 59, "let x =")),
            lines(20, 59, "let x =")
        );
        assert!(again
            .answer(READ, &args, lines(20, 59, "let x ="))
            .starts_with("[Argus]"));
        // Some of them are new.
        assert_eq!(
            again.answer(READ, &read(80, 60), lines(80, 139, "let x =")),
            lines(80, 139, "let x =")
        );
        // Another file, and another repository.
        for other in [
            json!({ "path": "src/b.rs" }),
            json!({ "path": "src/a.rs", "repo": "web" }),
        ] {
            assert_eq!(again.answer(READ, &other, lines(1, 100, "let x =")), whole);
        }
    }

    #[test]
    fn a_line_that_changed_is_given_with_those_around_it() {
        let mut again = Again::default();
        again.answer(READ, &read(1, 100), lines(1, 100, "let x ="));
        let changed = lines(1, 100, "let x =").replace("let x = 50 ", "let y = 50 ");
        assert_eq!(again.answer(READ, &read(1, 100), changed.clone()), changed);
        assert!(again.answer(READ, &read(1, 100), changed).starts_with("[Argus]"));
        // The old text is not what the model has now.
        assert_eq!(
            again.answer(READ, &read(1, 100), lines(1, 100, "let x =")),
            lines(1, 100, "let x =")
        );
    }

    #[test]
    fn the_same_answer_of_another_tool_is_one_line() {
        let mut again = Again::default();
        let found = "src/a.rs:1: total\n".repeat(60);
        let args = json!({ "text": "total", "folder": "src" });
        assert_eq!(again.answer("search_text", &args, found.clone()), found);
        let same = json!({ "folder": "src", "text": "total" });
        assert!(again
            .answer("search_text", &same, found.clone())
            .contains("same answer above"));
        let more = format!("{found}src/b.rs:9: total\n");
        assert_eq!(again.answer("search_text", &args, more.clone()), more);
        // What is short is always given.
        for _ in 0..3 {
            assert_eq!(again.answer("list_files", &args, "1 file".into()), "1 file");
        }
    }

    #[test]
    fn a_conversation_that_goes_on_knows_what_it_has_and_not_what_was_left_out() {
        let exchange = |from, to| Exchange {
            tool: READ.into(),
            args: read(from, to),
            output: lines(from, to, "let x ="),
        };
        let all = [exchange(1, 60), exchange(61, 120)];
        let mut again = Again::of(&all, 0);
        assert!(again
            .answer(READ, &read(1, 120), lines(1, 120, "let x ="))
            .starts_with("[Argus]"));
        let mut again = Again::of(&all, 1);
        assert_eq!(
            again.answer(READ, &read(1, 60), lines(1, 60, "let x =")),
            lines(1, 60, "let x =")
        );
        assert!(again
            .answer(READ, &read(61, 20), lines(61, 80, "let x ="))
            .starts_with("[Argus]"));
    }
}
