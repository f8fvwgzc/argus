//! Wire types and paths of questions about the code (DESIGN.md section 4, `POST ask`), tolerant like
//! [`super::models`].
//!
//! The daemon answers them from its code graph: no model is asked, and nothing is paid for. A
//! question outside the fixed forms comes back with `answered` false, the reason and the forms.

use serde_json::{Value, json};

use super::models::wire;

wire! {
    /// `GET ask/forms`: one question of every form.
    pub struct Forms {
        pub forms: Vec<String>,
    }

    /// `POST ask`. Only `reason`, `forms`, `candidates` and `why` are set when `answered` is false.
    pub struct Answer {
        pub answered: bool,
        pub form: String,
        /// The question as the daemon read it.
        pub understood: String,
        pub headline: String,
        pub groups: Vec<Group>,
        pub notes: Vec<String>,
        /// What else has the name, or names that are close to it.
        pub candidates: Vec<Candidate>,
        pub index: Index,
        pub reason: String,
        pub forms: Vec<String>,
        /// Why the graph could not be asked at all:
        /// `"unknown_folder" | "gone" | "indexing" | "busy" | "failed"`.
        pub why: Option<String>,
    }

    /// Rows that are equally sure.
    pub struct Group {
        pub title: String,
        /// `"certain" | "maybe" | "unknown"`; see [`Certainty`].
        pub certainty: String,
        pub rows: Vec<Row>,
        /// Rows that were left out.
        pub more: i64,
    }

    /// One thing of an answer. `path` is relative to the folder; `""` and 0 when it has no place.
    pub struct Row {
        pub text: String,
        pub name: String,
        pub path: String,
        pub line: i64,
        pub end_line: i64,
        pub via: String,
        pub id: String,
        /// The steps between the row and the subject, when there is more than one.
        pub chain: Vec<Step>,
    }

    /// One step of a chain.
    pub struct Step {
        pub text: String,
        pub path: String,
        pub line: i64,
        pub certainty: String,
        /// What it rests on when it is a guess; empty from an older daemon.
        pub guess: String,
    }

    /// Something the name can mean.
    pub struct Candidate {
        pub id: String,
        pub name: String,
        pub kind: String,
        pub path: String,
        pub line: i64,
    }

    /// What the answer was read from.
    pub struct Index {
        pub commit: String,
        pub files: i64,
        pub at: i64,
        /// False: files have changed since.
        pub fresh: bool,
    }
}

/// How sure a fact is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Certainty {
    /// Every link was read from the source.
    Certain,
    /// At least one link is a guess, most often matched by its name only.
    Maybe,
    /// There is something, but not what it leads to.
    Unknown,
}

impl Certainty {
    /// A word of a newer daemon reads as `Unknown`: it must not look surer than it is.
    pub fn parse(word: &str) -> Self {
        match word {
            "certain" => Self::Certain,
            "maybe" => Self::Maybe,
            _ => Self::Unknown,
        }
    }
}

impl Answer {
    /// The name has several meanings and one has to be chosen before there is an answer.
    pub fn asks_which(&self) -> bool {
        self.answered && self.groups.is_empty() && !self.candidates.is_empty()
    }

    /// Whether the rows already are the steps of one way, so that no chain is to be opened.
    pub fn is_way(&self) -> bool {
        self.form == "path"
    }
}

/// `ask`.
pub const ASK: &str = "ask";
/// `ask/forms`.
pub const FORMS: &str = "ask/forms";

/// The body of `POST ask`. `target`: the id of the thing that is meant.
pub fn body(repo: &str, question: &str, target: Option<&str>) -> Value {
    json!({ "repo": repo, "question": question, "target": target })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::models::from_value;

    #[test]
    fn an_answer_of_the_contract_is_read() {
        let answer: Answer = from_value(&json!({
            "ok": true, "answered": true, "form": "callers",
            "understood": "Who calls or uses `create_order`", "headline": "`create_order` has 1 caller.",
            "groups": [{"title": "In the code", "certainty": "maybe", "more": 3, "rows": [{
                "text": "a calls create_order", "name": "a", "path": "api/a.py", "line": 21, "end_line": 21,
                "via": "calls", "id": "5c0e", "chain": [
                    {"text": "a calls b", "path": "api/a.py", "line": 21, "certainty": "certain"},
                    {"text": "b calls create_order", "path": "api/b.py", "line": 4, "certainty": "maybe",
                     "guess": "name"}]}]}],
            "notes": ["One."], "candidates": [],
            "index": {"commit": "c0ffee", "files": 812, "at": 1_734_400_000, "fresh": true}}));
        assert!(answer.answered && !answer.asks_which() && !answer.is_way() && answer.why.is_none());
        let group = &answer.groups[0];
        assert_eq!((Certainty::parse(&group.certainty), group.more), (Certainty::Maybe, 3));
        let chain = &group.rows[0].chain;
        assert_eq!((chain[1].line, chain[1].guess.as_str()), (4, "name"));
        assert_eq!(chain[0].guess, "");
        assert!(answer.index.fresh && answer.index.files == 812);
    }

    #[test]
    fn a_refusal_has_its_reason_and_the_forms() {
        let no: Answer = from_value(&json!({
            "ok": true, "answered": false, "reason": "This folder is being indexed.", "why": "indexing",
            "forms": ["list services"]}));
        assert!(!no.answered && !no.asks_which());
        assert_eq!((no.why.as_deref(), no.forms.len()), (Some("indexing"), 1));
    }

    #[test]
    fn a_name_with_several_meanings_asks_which() {
        let which: Answer = from_value(&json!({
            "answered": true, "headline": "Several things are called `run`.", "groups": [],
            "candidates": [{"id": "1", "name": "a.run", "kind": "function", "path": "a.py", "line": 3}]}));
        assert!(which.asks_which());
    }

    #[test]
    fn a_word_that_is_not_known_is_not_taken_for_certain() {
        assert_eq!(Certainty::parse("certain"), Certainty::Certain);
        assert_eq!(Certainty::parse("proven"), Certainty::Unknown);
        assert_eq!(Certainty::parse(""), Certainty::Unknown);
    }

    #[test]
    fn the_body_names_the_thing_that_is_meant() {
        assert_eq!(
            body("/a", "who calls run", None),
            json!({"repo": "/a", "question": "who calls run", "target": null})
        );
        assert_eq!(body("/a", "q", Some("1,2"))["target"], "1,2");
    }
}
