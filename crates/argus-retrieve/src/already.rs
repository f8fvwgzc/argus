//! What a project already has for a request: the tables closest to it, the
//! components its pages share, and the shared parts the request names. Said
//! before anything is written, when it is cheap: whoever knows that a table or
//! a component is there does not make a second one.
//!
//! Everything named here is in the graph with a certain link or in a schema
//! file. A component that needs no import has only likely links, and that a table
//! is close is a matter of its name: both are said like that.

mod parts;
pub(crate) mod tables;

use crate::budget::count;
use crate::near_tables::words;
use crate::roles::is_identifier;
use crate::table_users::TableUsers;
use anyhow::Result;
use argus_core::schema::Table;
use argus_core::NodeRec;
use argus_store::GraphStore;
use std::collections::BTreeSet;

/// The heading of the section in a pack.
pub const HEADING: &str = "## Already there";
/// The last line of the section, when the request makes something.
const ADVICE: &str = "Use or extend what fits before you add another one.";
/// How a mark in [`Already::tells`] begins. No id of the graph does.
pub const TOLD: &str = "already there: ";

/// The section of a pack.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Already {
    pub text: String,
    /// A mark for each thing it tells. A conversation that keeps them is not
    /// told the same again.
    pub tells: Vec<String>,
}

/// Lines that belong together, under a title or with none (""), each with the
/// marks of what it tells.
struct Part {
    title: String,
    lines: Vec<(String, Vec<String>)>,
}

fn mark(what: &str, name: &str) -> String {
    format!("{TOLD}{what} {name}")
}

/// Words that say something is to be made or changed.
const MAKING: [&str; 32] = [
    "add",
    "allow",
    "build",
    "change",
    "create",
    "design",
    "extend",
    "implement",
    "improve",
    "include",
    "introduce",
    "keep",
    "let",
    "make",
    "migrate",
    "need",
    "new",
    "persist",
    "put",
    "record",
    "redesign",
    "rename",
    "replace",
    "save",
    "show",
    "split",
    "store",
    "support",
    "turn",
    "use",
    "want",
    "write",
];

/// Words that open a question.
const ASKING: [&str; 14] = [
    "how", "why", "what", "where", "who", "when", "which", "doe", "is", "are", "explain", "describe", "list", "tell",
];

/// Behind one of these stands what somebody does, and no name.
const DOES: [&str; 9] = ["to", "can", "cannot", "could", "may", "must", "should", "will", "would"];

/// And behind one of these often: `please store`, `and save`.
const BEFORE_A_VERB: [&str; 11] = [
    "also", "always", "and", "it", "not", "now", "please", "then", "they", "we", "you",
];

/// Behind one of these stands a thing, and in front of one of those.
const ITS: [&str; 11] = [
    "the", "a", "an", "this", "each", "every", "our", "my", "its", "their", "same",
];
const IS: [&str; 6] = ["is", "was", "has", "had", "does", "itself"];

/// Words of a request that say nothing about what it is about. A table or a
/// component is not found by one of these alone.
const FILLER: [&str; 117] = [
    "a",
    "about",
    "add",
    "after",
    "again",
    "all",
    "also",
    "an",
    "and",
    "another",
    "any",
    "are",
    "as",
    "at",
    "be",
    "been",
    "before",
    "between",
    "both",
    "build",
    "but",
    "by",
    "can",
    "change",
    "check",
    "could",
    "create",
    "do",
    "doe",
    "each",
    "every",
    "extend",
    "find",
    "fix",
    "for",
    "from",
    "get",
    "give",
    "go",
    "had",
    "has",
    "have",
    "how",
    "if",
    "implement",
    "in",
    "into",
    "is",
    "it",
    "its",
    "just",
    "keep",
    "last",
    "let",
    "like",
    "look",
    "make",
    "many",
    "may",
    "more",
    "most",
    "move",
    "much",
    "must",
    "my",
    "need",
    "new",
    "no",
    "not",
    "now",
    "of",
    "off",
    "old",
    "on",
    "one",
    "only",
    "or",
    "other",
    "our",
    "out",
    "over",
    "per",
    "please",
    "put",
    "remove",
    "same",
    "set",
    "should",
    "show",
    "so",
    "some",
    "still",
    "such",
    "take",
    "than",
    "that",
    "the",
    "their",
    "them",
    "then",
    "there",
    "these",
    "they",
    "this",
    "to",
    "too",
    "two",
    "up",
    "update",
    "use",
    "want",
    "we",
    "were",
    "when",
    "where",
    "which",
    "with",
];

/// A request as it is compared with names: its words in small letters, each as
/// one thing (`users` is `user`), and in their order.
pub(crate) struct Request {
    words: Vec<String>,
    set: BTreeSet<String>,
    /// Those of them that are no part of a name of the code: not `db` of `get_db_path`.
    plain: BTreeSet<String>,
    /// Names written as in code (`audit_log`, anything in back-ticks), in small letters.
    written: BTreeSet<String>,
}

impl Request {
    pub fn new(text: &str) -> Request {
        let words = words(text);
        let set = words.iter().cloned().collect();
        let parts: Vec<&str> = text.split('`').collect();
        let in_ticks = parts.iter().copied().skip(1).step_by(2);
        let is_part = |c: char| c.is_alphanumeric() || c == '_';
        let shaped = text.split(|c: char| !is_part(c)).filter(|w| w.contains('_'));
        let written = in_ticks.chain(shaped).map(bare).collect();
        // The last back-tick of an odd number closes nothing.
        let outside = parts.iter().enumerate();
        let outside = outside.filter(|(nth, _)| nth % 2 == 0 || nth + 1 == parts.len());
        let is_between = |c: char| c.is_whitespace() || c == '\'' || c == '\u{2019}';
        let each = outside.flat_map(|(_, part)| part.split(is_between));
        let each: Vec<&str> = each.filter(|word| !word.is_empty()).collect();
        let is_said = |nth: &usize| !is_name(each[*nth]) && !is_a_thing(&each, *nth);
        let said = (0..each.len()).filter(is_said);
        let plain = said.flat_map(|nth| self::words(each[nth])).collect();
        Request {
            words,
            set,
            plain,
            written,
        }
    }

    /// Whether it says one of these words itself, and not only within a name of the code.
    fn says_one(&self, words: &[&str]) -> bool {
        words.iter().any(|w| self.plain.contains(*w))
    }

    /// Whether something is to be done that one of these words says: `store the budget`, `is
    /// not saved`, and not `the sqlite store`.
    fn does_one(&self, words: &[&str]) -> bool {
        let is_verb = |at: usize| match at.checked_sub(1).map(|before| self.words[before].as_str()) {
            None => true,
            Some(before) => DOES.contains(&before) || BEFORE_A_VERB.contains(&before),
        };
        let is_form = |word: &str| word.ends_with("ed") || word.ends_with("ing");
        let mut places = self.words.iter().enumerate();
        places.any(|(at, w)| words.contains(&w.as_str()) && (is_form(w) || is_verb(at)))
    }

    /// Whether it has this name as the code writes it.
    fn writes(&self, name: &str) -> bool {
        self.written.contains(&bare(name))
    }

    fn has(&self, word: &str) -> bool {
        self.set.contains(word)
    }

    /// Whether this word only says what somebody does: `select` in "to select a row".
    fn is_done(&self, word: &str) -> bool {
        let before = |at: usize| at.checked_sub(1).map_or("", |at| self.words[at].as_str());
        let mut places = self.words.iter().enumerate().filter(|(_, w)| *w == word);
        self.has(word) && places.all(|(at, _)| DOES.contains(&before(at)))
    }

    fn has_any(&self, words: &[&str]) -> bool {
        words.iter().any(|w| self.has(w))
    }

    /// Whether these words stand in it one behind the other.
    fn says(&self, phrase: &[String]) -> bool {
        !phrase.is_empty() && self.words.windows(phrase.len()).any(|w| w == phrase)
    }

    /// Something is to be made or changed: not a question about what is there, and not only
    /// the name of a function that makes something (`Order.save`).
    pub fn makes(&self) -> bool {
        let asks = self.words.first().is_some_and(|w| ASKING.contains(&w.as_str()));
        !asks && self.says_one(&MAKING)
    }
}

/// Whether a word that mostly says that something is stored is only a thing here: `savings`,
/// and the store of `the store is empty` and `where store is a GraphStore`.
fn is_a_thing(words: &[&str], nth: usize) -> bool {
    let is_one = |nth: Option<usize>, of: &[&str]| {
        let word = nth.and_then(|nth| words.get(nth));
        word.is_some_and(|w| of.contains(&bare(w).as_str()))
    };
    let is_store = || is_one(Some(nth), &["store"]) && (is_one(nth.checked_sub(1), &ITS) || is_one(Some(nth + 1), &IS));
    is_one(Some(nth), &["savings"]) || is_store()
}

/// Whether a word is a name or a path of the code: `get_db_path`, `readTable`, `src/db/`.
fn is_name(word: &str) -> bool {
    is_identifier(word.trim_matches(|c: char| !c.is_alphanumeric()))
}

/// A name in small letters, without the signs of a label (`:User`) or of a call.
fn bare(name: &str) -> String {
    let signs = |c: char| !c.is_alphanumeric() && c != '_';
    name.trim_matches(signs).to_lowercase()
}

fn is_filler(word: &str) -> bool {
    FILLER.contains(&word)
}

/// The section of a pack about what is there, with its heading and without a
/// blank line in front, in at most `most` tokens. `None` when the project has
/// nothing that is close to the request.
///
/// `starts` are the starting points of the pack: they say in which package the
/// work is, and are not named again. `told` are the marks ([`Already::tells`])
/// of the sections that the conversation has already.
pub fn already_there(
    store: &dyn GraphStore,
    request: &str,
    starts: &[&NodeRec],
    told: &BTreeSet<String>,
    most: usize,
) -> Result<Option<Already>> {
    let request = Request::new(request);
    let makes = request.makes();
    let users = |id: &str, table: &Table| Ok(TableUsers::of(store, id, table)?.told());
    let mut parts = tables::parts(&store.schema()?, &request, told, &users)?;
    if makes {
        parts.extend(parts::parts(store, &request, starts, told)?);
    }
    let advice = if makes { count(ADVICE) + 1 } else { 0 };
    let mut left = most.saturating_sub(count(HEADING) + 1 + advice);
    let mut found = Already {
        text: HEADING.to_string(),
        tells: Vec::new(),
    };
    for part in parts {
        // A title stands only above a line that has room too.
        let mut title = Some(part.title).filter(|t| !t.is_empty());
        for (line, tells) in part.lines {
            let cost = count(&line) + 1 + title.as_ref().map_or(0, |t| count(t) + 1);
            if cost > left {
                continue;
            }
            left -= cost;
            for line in title.take().iter().chain([&line]) {
                found.text.push('\n');
                found.text.push_str(line);
            }
            found.tells.extend(tells);
        }
    }
    if found.tells.is_empty() {
        return Ok(None);
    }
    if makes {
        found.text.push('\n');
        found.text.push_str(ADVICE);
    }
    Ok(Some(found))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_words_of_a_request_are_compared_as_one_thing_each() {
        let r = Request::new("Add a column for the last errors to the `webhook_events` table.");
        assert!(r.has("error") && r.has("table") && r.has("webhook") && !r.has("errors"));
        assert!(r.says(&words("WebhookEvents")));
        assert!(!r.says(&words("event_webhook")));
        assert!(!r.says(&[]));
        assert!(r.writes("webhook_events") && r.writes("WEBHOOK_EVENTS") && !r.writes("column"));
        assert!(Request::new("extend `User` and audit_log").writes(":User"));
    }

    #[test]
    fn a_word_within_a_name_of_the_code_is_not_said() {
        let says = |text: &str| Request::new(text).says_one(&["db"]);
        for said in ["the db is locked", "Close the DB.", "the db's path", "a ` in the db"] {
            assert!(says(said), "{said}");
        }
        for name in ["get_db_path", "`db`", "src/db/open.rs", "openDb()", "Store.db"] {
            assert!(!says(&format!("fix the typo in {name}")), "{name}");
        }
    }

    #[test]
    fn a_store_and_savings_are_things_and_store_nothing() {
        let says = |text: &str| Request::new(text).says_one(&["store", "saving"]);
        for thing in [
            "the store is empty",
            "`store.get()` where store is a GraphStore",
            "The savings are wrong.",
        ] {
            assert!(!says(thing), "{thing}");
        }
        for done in [
            "store the budget",
            "functions that store a note",
            "let users store notes in the store",
            "saving the order fails",
        ] {
            assert!(says(done), "{done}");
        }
    }

    #[test]
    fn a_word_can_say_what_is_done_or_be_a_name() {
        let does = |text: &str| Request::new(text).does_one(&["store", "stored"]);
        for done in [
            "store the budget",
            "it should store it",
            "please store it",
            "is it stored?",
        ] {
            assert!(does(done), "{done}");
        }
        for name in ["the same in the sqlite store", "open the store"] {
            assert!(!does(name), "{name}");
        }
    }

    #[test]
    fn a_question_makes_nothing() {
        for made in [
            "add a dialog",
            "We need a table for fines",
            "store the token count of each request",
            "please show a spinner while it loads",
        ] {
            assert!(Request::new(made).makes(), "{made}");
        }
        for asked in [
            "how do we store the token count?",
            "what tables are there",
            "why is the page slow",
            "fix the failing test",
            "`Order.save` must not lose the note",
            "get_token_store is called too early",
        ] {
            assert!(!Request::new(asked).makes(), "{asked}");
        }
    }

    #[test]
    fn the_lists_of_words_hold_each_word_once_and_as_it_is_compared() {
        for list in [&MAKING[..], &FILLER[..]] {
            let mut sorted = list.to_vec();
            sorted.sort_unstable();
            sorted.dedup();
            assert_eq!(sorted.len(), list.len());
            for word in list {
                assert_eq!(words(word), [*word], "{word}");
            }
        }
    }
}
