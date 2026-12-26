//! The questions that are understood, as data.
//!
//! A question is matched word by word against [`PATTERNS`], the first that fits
//! wins, and a question that fits none is not answered: what looks almost right
//! would be answered as something else. In a pattern
//!
//! * `who|what` is one word out of several, `[the]` a word that may be missing,
//! * `{x}` is a name: one word, or anything in back-ticks or quotes, also an
//!   endpoint (`GET /orders/{id}`), with its kind in front or behind (`table
//!   orders`, `the orders table`),
//! * `{n}` is one of the things that can be counted or listed.

use crate::names::METHODS;
use argus_core::NodeLabel;
use serde::{Deserialize, Serialize};

/// The fixed forms.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Form {
    /// Where is X defined.
    Defined,
    /// Who calls or uses X.
    Callers,
    /// What does X call or use.
    Calls,
    /// What is affected when X changes.
    Impact,
    /// Which tests cover X.
    Tests,
    /// Which endpoints use table T.
    EndpointsOfTable,
    /// Which tables does X use.
    Tables,
    /// What depends on X.
    Dependents,
    /// What does X depend on.
    Dependencies,
    /// How does A reach B.
    Path,
    /// Who reads or writes table T.
    TableUsers,
    /// How many of a kind there are.
    Count,
    /// Which of a kind there are.
    List,
    /// A name alone: what it is, who calls it, what it calls, its tests.
    Card,
}

/// Reading, writing, or either.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Access {
    #[default]
    Any,
    Read,
    Write,
}

/// What can be counted and listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Things {
    Files,
    Symbols,
    Functions,
    Classes,
    Constants,
    Endpoints,
    Tables,
    Queues,
    Services,
    Tests,
}

/// What the word beside a name says the name is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hint {
    Label(NodeLabel),
    /// A symbol of one of these kinds.
    Kinds(&'static [&'static str]),
    Symbol,
}

/// A name in a question, as it was written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Name {
    pub text: String,
    pub hint: Option<Hint>,
}

/// A question that fits a form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub form: Form,
    pub access: Access,
    pub names: Vec<Name>,
    pub things: Option<Things>,
}

struct Pattern {
    form: Form,
    access: Access,
    text: &'static str,
}

const fn p(form: Form, text: &'static str) -> Pattern {
    Pattern {
        form,
        access: Access::Any,
        text,
    }
}

const fn reads(form: Form, text: &'static str) -> Pattern {
    Pattern {
        form,
        access: Access::Read,
        text,
    }
}

const fn writes(form: Form, text: &'static str) -> Pattern {
    Pattern {
        form,
        access: Access::Write,
        text,
    }
}

/// In order: where two patterns fit, the first says what is meant.
const PATTERNS: &[Pattern] = {
    use Form::*;
    &[
        // ---- counting and listing: their words must not be taken for names
        p(Count, "how many {n} [are|is] [there] [in] [this|the] [repository|repo|project|graph|code|codebase]"),
        p(Count, "how many {n} does this|the repository|repo|project have"),
        p(Count, "count [all] [the] {n}"),
        p(Count, "number of {n}"),
        p(List, "list|show [me] [all] [the] {n} [in] [this|the] [repository|repo|project|graph|code|codebase]"),
        p(List, "what|which {n} are|is there [in] [this|the] [repository|repo|project|graph|code|codebase]"),
        p(List, "what|which {n} exist"),
        p(List, "what|which {n} does this|the repository|repo|project have"),
        p(List, "what are the {n}"),
        p(List, "all [the] {n}"),
        // ---- where
        p(Defined, "where is|are {x} [defined|declared|implemented|written|located]"),
        p(Defined, "where is|are {x} defined|declared|implemented in"),
        p(Defined, "where is the definition|declaration|implementation of {x}"),
        p(Defined, "where do|does|can i|we find {x}"),
        p(Defined, "[find|show] [me] [the] definition|declaration|location of {x}"),
        p(Defined, "which|what file defines|declares|implements|contains {x}"),
        p(Defined, "in which|what file is {x} [defined|declared|implemented]"),
        // ---- tables
        reads(EndpointsOfTable, "which|what endpoints|endpoint|routes|apis read|reads [from] {x}"),
        writes(EndpointsOfTable, "which|what endpoints|endpoint|routes|apis write|writes [to|into] {x}"),
        p(EndpointsOfTable, "which|what endpoints|endpoint|routes|apis use|uses|touch|reach|access|need {x}"),
        p(EndpointsOfTable, "which|what endpoints|routes|apis read|write or|and write|read {x}"),
        p(EndpointsOfTable, "[the] endpoints that use|read|write|touch|reach {x}"),
        reads(Tables, "which|what tables|table does|do {x} read [from]"),
        writes(Tables, "which|what tables|table does|do {x} write [to|into]"),
        p(Tables, "which|what tables|table does|do {x} use|touch|reach|access|need"),
        p(Tables, "which|what tables|table does|do {x} read|write or|and write|read"),
        p(Tables, "which|what tables|table are used|touched|reached by {x}"),
        reads(Tables, "which|what tables|table are read by {x}"),
        writes(Tables, "which|what tables|table are written by {x}"),
        p(Tables, "[the] tables used by {x}"),
        // ---- tests
        p(Tests, "which|what tests|test cover|covers|test|tests|check|checks|exercise|exercises|run|runs|reach|reaches|use|uses|call|calls {x}"),
        p(Tests, "which|what tests should|must|do i|we run if|when|after i|we change|changed|changing|edit|touch {x}"),
        p(Tests, "which|what tests should|must|do i|we run for {x}"),
        p(Tests, "which|what tests are there for {x}"),
        p(Tests, "what|who tests|covers {x}"),
        p(Tests, "[list|show] [the] tests for|of|covering {x}"),
        p(Tests, "is {x} tested|covered [by] [tests|a] [test]"),
        p(Tests, "where is {x} tested"),
        // ---- change
        p(Impact, "what|who breaks|fails|changes if|when {x} changes|breaks|fails|goes"),
        p(Impact, "what|who breaks|fails|changes if|when {x} is changed|removed|renamed|deleted|gone"),
        p(Impact, "what|who breaks|fails|changes if|when i|we change|edit|rename|delete|remove|touch|drop {x}"),
        p(Impact, "what|who will|would|could|can|does break|fail|change if|when {x} changes"),
        p(Impact, "what|who will|would|could|can|does break|fail|change if|when i|we change|edit|rename|delete|remove|touch|drop {x}"),
        p(Impact, "what|who do|would|will|could i|we break if|when i|we change|edit|rename|delete|remove|touch|drop {x}"),
        p(Impact, "what|who is|gets affected if|when {x} changes"),
        p(Impact, "what|who is|gets affected if|when {x} is changed|removed|renamed|deleted"),
        p(Impact, "what|who is|gets affected if|when i|we change|edit|rename|delete|remove|touch|drop {x}"),
        p(Impact, "what|who is|gets affected by {x}"),
        p(Impact, "what|who is|gets affected by a|the change|changes of|to|in {x}"),
        p(Impact, "what|who is|gets affected by changing {x}"),
        p(Impact, "what happens if|when {x} changes"),
        p(Impact, "what happens if|when {x} is changed|removed|renamed|deleted"),
        p(Impact, "what happens if|when i|we change|edit|rename|delete|remove|touch|drop {x}"),
        p(Impact, "what does {x} affect"),
        p(Impact, "what does changing {x} affect|break"),
        p(Impact, "what does a|the change of|to|in {x} affect|break"),
        p(Impact, "[what] [is] [the] impact of changing|removing|renaming {x}"),
        p(Impact, "[what] [is] [the] impact of a|the change|changes of|to|in {x}"),
        p(Impact, "[what] [is] [the] impact of|on {x}"),
        // ---- from A to B
        p(Path, "how does|do|can|could|is {a} reach|reaches|call|calls|get|gets|lead|leads|use|uses|connect|connected [to] {b}"),
        p(Path, "how do|can i|we|you get from {a} to {b}"),
        p(Path, "how is {b} reached|called|used from|by {a}"),
        p(Path, "does|can {a} reach|call|use [to] {b}"),
        p(Path, "does {a} lead to {b}"),
        p(Path, "[show|find] [me] [is|what] [there|is] [a|the] path|way|route|chain|flow from {a} to {b}"),
        p(Path, "[show|find] [me] [the|a] path|way|chain|flow between {a} and {b}"),
        // ---- depends on
        p(Dependencies, "what|who|which does|do {x} depend|depends|rely on"),
        p(Dependencies, "what|which services|service does|do {x} depend|rely on"),
        p(Dependencies, "what|which services|service does|do {x} need|use|call"),
        p(Dependencies, "what does {x} need"),
        p(Dependencies, "[what] [are] [list|show] [the] dependencies of {x}"),
        p(Dependents, "what|who|which depends|depend|relies|rely on {x}"),
        p(Dependents, "what|which services|service|code|files depends|depend|relies|rely on {x}"),
        p(Dependents, "what|which services|service need|needs|use|uses|call|calls {x}"),
        p(Dependents, "what|who needs {x}"),
        p(Dependents, "[what] [are] [list|show] [the] dependents of {x}"),
        // ---- readers, writers, publishers, consumers
        p(TableUsers, "who|what reads|read|writes|write or|and writes|write|reads|read [to|from] {x}"),
        p(TableUsers, "who|what reads|read from or|and writes|write to {x}"),
        reads(TableUsers, "who|what reads|read [from] {x}"),
        writes(TableUsers, "who|what writes|write|fills|inserts [to|into|in] {x}"),
        reads(TableUsers, "who|what|which functions|code|files read|reads [from] {x}"),
        writes(TableUsers, "who|what|which functions|code|files write|writes [to|into] {x}"),
        reads(TableUsers, "where is {x} read [from]"),
        writes(TableUsers, "where is {x} written [to]"),
        reads(TableUsers, "[the] readers of {x}"),
        writes(TableUsers, "[the] writers of {x}"),
        writes(TableUsers, "who|what publishes|publish|sends|send [to] {x}"),
        reads(TableUsers, "who|what consumes|consume|receives|receive [from] {x}"),
        reads(TableUsers, "who|what listens|listen|subscribes|subscribe to {x}"),
        // ---- calls
        p(Callers, "who|what|which calls|call|uses|use|invokes|invoke|references|reference|imports|import {x}"),
        p(Callers, "who|what is|are calling|using|importing {x}"),
        p(Callers, "what|which functions|function|methods|method|code|files|file|places|symbols|classes|modules calls|call|uses|use|invoke|invokes|reference|references|import|imports {x}"),
        p(Callers, "where is|are {x} called|used|referenced|invoked|imported [from]"),
        p(Callers, "where do we call|use {x}"),
        p(Callers, "[who] [are] [list|show|find] [me] [all] [the] callers|users|usages|uses|references of|to {x}"),
        p(Callers, "who|what|which function|code handles|implements|serves {x}"),
        p(Callers, "who|what handles|serves {x}"),
        p(Calls, "what|who|which does|do {x} call|use|invoke|run|reference"),
        p(Calls, "what|which functions|methods|code|symbols does|do {x} call|use|invoke"),
        p(Calls, "what|which endpoints|apis|queues does|do {x} call|use|reach"),
        p(Calls, "what is|gets called|used by {x}"),
        p(Calls, "what|which functions|methods are called|used by {x}"),
        p(Calls, "[what] [are] [list|show] [the] callees of {x}"),
        // ---- a name alone
        p(Card, "what is|are {x}"),
        p(Card, "tell me about {x}"),
        p(Card, "describe {x}"),
        p(Card, "{x}"),
    ]
};

/// One question of every form, for a person who asks what can be asked.
pub const EXAMPLES: [&str; 16] = [
    "where is create_order defined",
    "who calls create_order",
    "what does create_order call",
    "what breaks if create_order changes",
    "which tests cover create_order",
    "which endpoints use table orders",
    "which tables does POST /orders use",
    "what depends on service orders_api",
    "what does service orders_api depend on",
    "how does create_order reach send_email",
    "who reads table orders",
    "who writes table orders",
    "how many endpoints are there",
    "list services",
    "orders_api/routes.py",
    "create_order",
];

/// Words that stand beside a name and say what it is.
fn hint(word: &str) -> Option<Hint> {
    use argus_core::kind;
    Some(match word {
        "file" | "module" | "package" => Hint::Label(NodeLabel::File),
        "service" => Hint::Label(NodeLabel::Service),
        "endpoint" | "route" | "api" => Hint::Label(NodeLabel::ApiEndpoint),
        "table" => Hint::Label(NodeLabel::DbTable),
        "queue" | "topic" | "exchange" => Hint::Label(NodeLabel::Queue),
        "function" => Hint::Kinds(&[kind::FUNCTION, kind::METHOD]),
        "method" => Hint::Kinds(&[kind::METHOD, kind::FUNCTION]),
        "class" | "struct" => Hint::Kinds(&[kind::CLASS, kind::TYPE]),
        "interface" | "trait" => Hint::Kinds(&[kind::INTERFACE, kind::CLASS]),
        "type" => Hint::Kinds(&[kind::TYPE, kind::CLASS, kind::INTERFACE, kind::ENUM]),
        "enum" => Hint::Kinds(&[kind::ENUM]),
        // `const Button = () => …` is a function in the graph.
        "constant" | "const" | "variable" => Hint::Kinds(&[kind::CONSTANT, kind::FUNCTION]),
        "symbol" => Hint::Symbol,
        _ => return None,
    })
}

fn things(word: &str) -> Option<Things> {
    Some(match word {
        "file" | "files" => Things::Files,
        "symbol" | "symbols" => Things::Symbols,
        "function" | "functions" | "methods" => Things::Functions,
        "class" | "classes" => Things::Classes,
        "constant" | "constants" => Things::Constants,
        "endpoint" | "endpoints" | "routes" | "apis" => Things::Endpoints,
        "table" | "tables" => Things::Tables,
        "queue" | "queues" | "topics" => Things::Queues,
        "service" | "services" => Things::Services,
        "test" | "tests" => Things::Tests,
        _ => return None,
    })
}

/// One word of a question. `quoted` text is always a name.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Word {
    text: String,
    quoted: bool,
}

impl Word {
    fn is(&self, word: &str) -> bool {
        !self.quoted && self.text.eq_ignore_ascii_case(word)
    }

    fn lower(&self) -> String {
        if self.quoted {
            String::new()
        } else {
            self.text.to_ascii_lowercase()
        }
    }
}

/// Split a question into words. What stands in back-ticks or quotes is one
/// word; `GET /orders/{id}` is one word; the mark at the end is dropped.
fn words(question: &str) -> Vec<Word> {
    let mut out: Vec<Word> = Vec::new();
    let mut rest = question
        .trim()
        .trim_end_matches(|c: char| matches!(c, '?' | '!' | '.') || c.is_whitespace());
    while !rest.is_empty() {
        rest = rest.trim_start();
        let Some(first) = rest.chars().next() else { break };
        let close = match first {
            '`' | '"' | '\'' => Some(first),
            '\u{201c}' => Some('\u{201d}'),
            '\u{2018}' => Some('\u{2019}'),
            _ => None,
        };
        if let Some(close) = close {
            let inside = &rest[first.len_utf8()..];
            if let Some(end) = inside.find(close).filter(|end| !inside[..*end].trim().is_empty()) {
                out.push(Word {
                    text: inside[..end].trim().to_string(),
                    quoted: true,
                });
                rest = &inside[end + close.len_utf8()..];
                continue;
            }
        }
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        let text = rest[..end].trim_end_matches([',', ';']);
        if !text.is_empty() {
            out.push(Word {
                text: text.to_string(),
                quoted: false,
            });
        }
        rest = &rest[end..];
    }
    // An HTTP method and a path are one name.
    let mut joined: Vec<Word> = Vec::new();
    for w in out {
        let verb = joined
            .last()
            .is_some_and(|p| !p.quoted && METHODS.contains(&p.text.as_str()));
        if verb && !w.quoted && w.text.starts_with('/') {
            if let Some(p) = joined.last_mut() {
                p.text = format!("{} {}", p.text, w.text);
                p.quoted = true;
            }
        } else {
            joined.push(w);
        }
    }
    joined
}

/// Words of English that are never a name on their own, so that a question in
/// other words is refused instead of being answered for its first noun.
const NOT_A_NAME: &[&str] = &[
    "a",
    "an",
    "the",
    "this",
    "that",
    "these",
    "those",
    "it",
    "its",
    "i",
    "we",
    "you",
    "my",
    "our",
    "your",
    "all",
    "any",
    "some",
    "every",
    "each",
    "other",
    "there",
    "here",
    "and",
    "or",
    "not",
    "to",
    "of",
    "in",
    "on",
    "for",
    "by",
    "with",
    "from",
    "is",
    "are",
    "was",
    "does",
    "do",
    "did",
    "who",
    "what",
    "which",
    "where",
    "when",
    "why",
    "how",
    "if",
    "then",
    "code",
    "me",
    "us",
    "them",
    "everything",
    "something",
    "anything",
    "nothing",
];

#[derive(Default, Clone)]
struct Taken {
    /// (slot, name)
    names: Vec<(char, Name)>,
    things: Option<Things>,
}

/// The names one capture can be, longest first: with its kind in front, with
/// its kind behind, alone. Each with the number of words it takes.
fn names_at(words: &[Word]) -> Vec<(usize, Name)> {
    let mut out = Vec::new();
    let article = usize::from(words.first().is_some_and(|w| w.is("the")));
    let rest = &words[article..];
    let plain = |w: &Word| w.quoted || !NOT_A_NAME.contains(&w.lower().as_str());
    let name = |w: &Word, hint: Option<Hint>| Name {
        text: w.text.clone(),
        hint,
    };
    if let [kind, w, ..] = rest {
        if let Some(h) = hint(&kind.lower()) {
            if plain(w) {
                out.push((article + 2, name(w, Some(h))));
            }
        }
        // `the orders table`: only with the article, or "orders service" could
        // be two names.
        if let Some(h) = hint(&w.lower()) {
            if plain(kind) {
                out.push((article + 2, name(kind, Some(h))));
            }
        }
    }
    // "the" in front of a bare word speaks of a thing, not of a name ("the bug").
    if let Some(w) = rest.first().filter(|w| plain(w) && (article == 0 || w.quoted)) {
        out.push((article + 1, name(w, None)));
    }
    out
}

fn fits(pattern: &[&str], words: &[Word], taken: &Taken) -> Option<Taken> {
    let Some((part, after)) = pattern.split_first() else {
        return words.is_empty().then(|| taken.clone());
    };
    match *part {
        "{n}" => {
            let found = things(&words.first()?.lower())?;
            let next = Taken {
                things: Some(found),
                ..taken.clone()
            };
            fits(after, &words[1..], &next)
        }
        slot if slot.starts_with('{') => {
            let slot = slot.chars().nth(1)?;
            names_at(words).into_iter().find_map(|(used, name)| {
                let mut next = taken.clone();
                next.names.push((slot, name));
                fits(after, &words[used..], &next)
            })
        }
        optional if optional.starts_with('[') => {
            let choices = optional.trim_matches(['[', ']']);
            if words.first().is_some_and(|w| choices.split('|').any(|c| w.is(c))) {
                if let Some(found) = fits(after, &words[1..], taken) {
                    return Some(found);
                }
            }
            fits(after, words, taken)
        }
        choices => {
            if choices.split('|').any(|c| words.first().is_some_and(|w| w.is(c))) {
                fits(after, &words[1..], taken)
            } else {
                None
            }
        }
    }
}

/// The form a question fits, with its names in the order the form has them
/// (for a path: from, to). `None` when it fits none.
pub fn understand(question: &str) -> Option<Asked> {
    let mut words = words(question);
    // "please" and a greeting say nothing about the question.
    words.retain(|w| !w.is("please"));
    if words.is_empty() || words.len() > 24 {
        return None;
    }
    PATTERNS.iter().find_map(|p| {
        let parts: Vec<&str> = p.text.split(' ').collect();
        let mut taken = fits(&parts, &words, &Taken::default())?;
        taken.names.sort_by_key(|(slot, _)| *slot);
        Some(Asked {
            form: p.form,
            access: p.access,
            names: taken.names.into_iter().map(|(_, n)| n).collect(),
            things: taken.things,
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form(q: &str) -> Option<(Form, Vec<String>)> {
        understand(q).map(|a| (a.form, a.names.into_iter().map(|n| n.text).collect()))
    }

    #[test]
    fn every_example_is_understood() {
        let seen: Vec<Form> = EXAMPLES
            .iter()
            .map(|q| understand(q).unwrap_or_else(|| panic!("{q}")).form)
            .collect();
        use Form::*;
        assert_eq!(
            seen,
            [
                Defined,
                Callers,
                Calls,
                Impact,
                Tests,
                EndpointsOfTable,
                Tables,
                Dependents,
                Dependencies,
                Path,
                TableUsers,
                TableUsers,
                Count,
                List,
                Card,
                Card
            ]
        );
    }

    #[test]
    fn a_form_has_many_wordings() {
        use Form::*;
        for (q, want, names) in [
            ("Where is `create_order` defined?", Defined, vec!["create_order"]),
            ("where is the function create_order", Defined, vec!["create_order"]),
            ("which file defines Cart.total", Defined, vec!["Cart.total"]),
            ("what uses orders_api/repo.py?", Callers, vec!["orders_api/repo.py"]),
            ("where is render used?", Callers, vec!["render"]),
            ("show me all callers of \"render\"", Callers, vec!["render"]),
            ("what functions call render", Callers, vec!["render"]),
            ("who handles POST /orders", Callers, vec!["POST /orders"]),
            ("what does Cart::total call?", Calls, vec!["Cart::total"]),
            ("what breaks when I rename create_order?", Impact, vec!["create_order"]),
            ("what is affected if the orders table changes", Impact, vec!["orders"]),
            ("impact of changing create_order", Impact, vec!["create_order"]),
            (
                "which tests should I run if I change create_order",
                Tests,
                vec!["create_order"],
            ),
            ("is create_order tested?", Tests, vec!["create_order"]),
            ("which endpoints write to orders", EndpointsOfTable, vec!["orders"]),
            (
                "which tables does GET /orders/{id} read?",
                Tables,
                vec!["GET /orders/{id}"],
            ),
            ("which services depend on orders_api", Dependents, vec!["orders_api"]),
            (
                "what does the notifier service depend on",
                Dependencies,
                vec!["notifier"],
            ),
            ("path from a.py to b.py", Path, vec!["a.py", "b.py"]),
            (
                "how is send_email reached from create_order",
                Path,
                vec!["create_order", "send_email"],
            ),
            (
                "does create_order call send_email?",
                Path,
                vec!["create_order", "send_email"],
            ),
            ("who publishes to order.created", TableUsers, vec!["order.created"]),
            ("who reads and writes orders", TableUsers, vec!["orders"]),
            ("how many tests are there in this repository?", Count, vec![]),
            ("which endpoints are there", List, vec![]),
            ("how many constants are there", Count, vec![]),
            ("who uses the constant MAX_ITEMS", Callers, vec!["MAX_ITEMS"]),
            ("what is create_order?", Card, vec!["create_order"]),
        ] {
            let names: Vec<String> = names.into_iter().map(str::to_string).collect();
            assert_eq!(form(q), Some((want, names)), "{q}");
        }
    }

    #[test]
    fn a_word_beside_a_name_says_what_it_is() {
        let hint = |q: &str| understand(q).unwrap().names[0].hint;
        assert_eq!(hint("who reads table orders"), Some(Hint::Label(NodeLabel::DbTable)));
        assert_eq!(
            hint("who reads the orders table"),
            Some(Hint::Label(NodeLabel::DbTable))
        );
        assert_eq!(hint("who reads orders"), None);
        assert_eq!(
            hint("who calls the method send"),
            Some(Hint::Kinds(&["method", "function"]))
        );
        for q in ["where is const MAX_ITEMS", "who uses the MAX_ITEMS variable"] {
            assert_eq!(hint(q), Some(Hint::Kinds(&["constant", "function"])), "{q}");
        }
        // A thing can be called like a kind.
        assert_eq!(form("who calls service"), Some((Form::Callers, vec!["service".into()])));
        assert_eq!(
            form("who calls `the thing`"),
            Some((Form::Callers, vec!["the thing".into()]))
        );
    }

    #[test]
    fn what_fits_no_form_is_not_guessed() {
        for q in [
            "",
            "?",
            "why is this slow",
            "how do I add an endpoint",
            "who calls create order",
            "who calls",
            "who wrote create_order",
            "what does it call",
            "explain the code",
            "fix create_order",
            "where is the bug",
            "which endpoints are slow",
            "how many lines of code are there",
            "does anyone use create_order and why",
            "what is the meaning of life",
        ] {
            assert_eq!(form(q), None, "{q}");
        }
    }

    #[test]
    fn every_pattern_is_written_in_the_grammar() {
        for p in PATTERNS {
            for part in p.text.split(' ') {
                assert!(!part.is_empty(), "{}", p.text);
                if part.starts_with('{') {
                    assert!(["{x}", "{a}", "{b}", "{n}"].contains(&part), "{}", p.text);
                } else {
                    assert_eq!(part.starts_with('['), part.ends_with(']'), "{}", p.text);
                    let inner = part.trim_matches(['[', ']']);
                    assert!(
                        inner.chars().all(|c| c.is_ascii_lowercase() || c == '|') && !inner.contains("||"),
                        "{}",
                        p.text
                    );
                }
            }
        }
    }
}
