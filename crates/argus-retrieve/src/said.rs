//! How much of a request a symbol says too. The words of both are compared by their
//! stems, and words that every request has do not count: `commit this and go on` says
//! nothing about any code, whatever symbol is called `next`.

use argus_core::words::{is_function_word, stem, TASK_WORDS};
use argus_core::{split_words, Hit};
use std::collections::BTreeSet;

/// Words about working on code, in no matter which project.
const ABOUT_WORK: [&str; 32] = [
    "again", "branch", "change", "check", "code", "command", "commit", "error", "explain", "file", "function",
    "machine", "merge", "message", "name", "output", "plan", "project", "pull", "push", "result", "run", "say",
    "session", "show", "start", "step", "stop", "test", "work", "write", "wrong",
];

/// Stems of a request in the name and the place of a symbol that are enough to
/// tell that the request is about it, ...
const IN_PLACE: usize = 2;
/// ... and in all that the index has of it, its comment too.
const IN_TEXT: usize = 3;

/// The stems of the words of a request that say something.
pub struct Said(BTreeSet<String>);

impl Said {
    pub fn new(request: &str) -> Said {
        Said::of_words(split_words(request).iter().map(String::as_str))
    }

    /// Of the words of a request as `argus_core::split_words` gives them.
    pub fn of_words<'a>(words: impl IntoIterator<Item = &'a str>) -> Said {
        let work: BTreeSet<String> = ABOUT_WORK.iter().chain(TASK_WORDS).map(|w| stem(w)).collect();
        let telling = words.into_iter().filter(|w| w.len() > 2 && !is_function_word(w));
        Said(telling.map(stem).filter(|s| !work.contains(s)).collect())
    }

    /// Without the words of these names: a request that writes a name says no more
    /// than the name with them.
    pub fn without<'a>(mut self, names: impl IntoIterator<Item = &'a str>) -> Said {
        for name in names {
            for word in split_words(name) {
                self.0.remove(&stem(&word));
            }
        }
        self
    }

    pub fn how_many(&self) -> usize {
        self.0.len()
    }

    /// How many of them stand in a text.
    pub fn count(&self, text: &str) -> usize {
        let there: BTreeSet<String> = split_words(text).iter().map(|w| stem(w)).collect();
        self.0.intersection(&there).count()
    }

    /// How many of them stand in the name, the class and the path of a symbol.
    pub fn in_place(&self, hit: &Hit) -> usize {
        // The part of an SQL file about the table `orders` is called `table orders`,
        // and a request for some new table is not about that one.
        let name = hit.qualified_name.replace(".table ", ".").replace(".view ", ".");
        self.count(&format!("{name} {}", hit.file_path))
    }

    /// Whether the request is about this symbol. `text` is what it is searched by.
    pub fn is_about(&self, hit: &Hit, text: &str) -> bool {
        self.in_place(hit) >= IN_PLACE || self.count(text) >= IN_TEXT
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(qualified_name: &str, file_path: &str) -> Hit {
        Hit {
            id: String::new(),
            name: String::new(),
            qualified_name: qualified_name.into(),
            kind: String::new(),
            file_path: file_path.into(),
            service: String::new(),
            start_line: 1,
            end_line: 2,
            is_test: false,
            score: 1.0,
        }
    }

    #[test]
    fn forms_of_a_word_count_as_the_word_and_once() {
        let said = Said::new("Renewing a book twice should not renew the borrowed books");
        assert_eq!(said.in_place(&hit("lib.renewal.renewBook", "lib/renewal.ts")), 2);
        assert_eq!(said.in_place(&hit("lib.loans.return_it", "lib/loans.py")), 0);
    }

    #[test]
    fn the_comment_counts_when_three_words_of_it_are_said() {
        let said = Said::new("the late fee is wrong when a book is renewed");
        let days = hit("lib.overdue.overdueDays", "lib/overdue.ts");
        assert!(said.is_about(
            &days,
            "overdue days nobody pays a late fee once a renewal has covered them"
        ));
        assert!(!said.is_about(&days, "overdue days nobody pays a late payment"));
    }

    #[test]
    fn the_words_of_a_written_name_speak_for_no_other_symbol() {
        let said = Said::new("create_order must also log the delivery");
        let publish = hit("api.events.publish_order_created", "api/events.py");
        assert_eq!(said.in_place(&publish), 2);
        let said = said.without(["create_order"]);
        assert_eq!(said.in_place(&publish), 0);
        assert_eq!(said.in_place(&hit("audit.log_delivery", "audit.py")), 2);
    }

    #[test]
    fn a_new_table_is_not_every_table_of_a_schema() {
        let members = hit("db.schema.schema.sql.table members", "db/schema.sql");
        assert_eq!(
            Said::new("create a table for the fines of a member").in_place(&members),
            1
        );
        assert_eq!(
            Said::new("the members in db/schema.sql need a phone").in_place(&members),
            3
        );
    }

    #[test]
    fn words_of_every_request_say_nothing() {
        let next = hit("app.steps.next_step", "app/steps/commit_message.py");
        for request in [
            "yes please go on with the next step",
            "commit this with a good message",
            "run the tests again and show me the output of the command",
            "what is wrong with the file",
            "",
        ] {
            assert_eq!(Said::new(request).in_place(&next), 0, "{request}");
        }
    }

    #[test]
    fn the_words_about_work_are_in_order_and_in_small_letters() {
        assert!(ABOUT_WORK.windows(2).all(|w| w[0] < w[1]));
        assert!(ABOUT_WORK.iter().all(|w| w.chars().all(|c| c.is_ascii_lowercase())));
    }
}
