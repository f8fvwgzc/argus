//! What the files of a graph are for, and what that means for the order in
//! which things are shown: first what people write and change, then what a
//! program wrote or somebody copied, last what only stands in for the real
//! thing. Nothing is hidden that is asked for by its name.

use crate::members::Members;
use crate::seeds::search;
use anyhow::Result;
use argus_core::{fact, kind, split_words, Hit, NodeLabel, NodeRec};
use argus_index::{lang_of, role};
use argus_store::GraphStore;
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

pub use argus_index::role::Role;

/// The role of every file of a graph.
#[derive(Debug, Clone, Default)]
pub struct Roles {
    /// Of the files whose text says more than their path.
    said: HashMap<String, Role>,
}

/// How far back something stands among others of its name.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum Place {
    /// People write and change it.
    #[default]
    First,
    /// Generated or copied: who wants to change it looks elsewhere.
    SecondHand,
    /// A test, or what stands in for the real thing.
    ForTests,
}

impl Roles {
    pub fn read(store: &dyn GraphStore) -> Result<Roles> {
        let said = store.facts_of_kind(fact::ROLE)?;
        Ok(Roles {
            said: said
                .into_iter()
                .filter_map(|f| Some((f.file_path, Role::parse(&f.key)?)))
                .collect(),
        })
    }

    pub fn of(&self, path: &str) -> Role {
        self.said.get(path).copied().unwrap_or_else(|| role::of_path(path))
    }

    /// A table, an endpoint, a queue or a service is what it is, whatever the file
    /// is for that says so.
    pub fn place(&self, n: &NodeRec) -> Place {
        match n.label {
            _ if n.is_test => Place::ForTests,
            NodeLabel::Symbol | NodeLabel::File => self.place_of(&n.file_path),
            _ => Place::First,
        }
    }

    pub fn place_of(&self, path: &str) -> Place {
        match self.of(path) {
            Role::Code | Role::Test => Place::First,
            Role::Generated | Role::Vendored | Role::Minified => Place::SecondHand,
            Role::Fixture => Place::ForTests,
        }
    }

    /// Said in a list behind what people do not write and change: `[generated]`.
    pub fn mark(&self, path: &str) -> &'static str {
        match self.of(path) {
            Role::Code | Role::Test => "",
            Role::Fixture => "  [fixture]",
            Role::Vendored => "  [vendored]",
            Role::Generated => "  [generated]",
            Role::Minified => "  [minified]",
        }
    }

    /// The hits of a search, best first, after what people do not write has lost
    /// most of its weight.
    pub fn search(&self, store: &dyn GraphStore, text: &str, limit: usize) -> Result<Vec<Hit>> {
        let hits = search(store, text, None, limit * WIDER)?;
        Ok(weighed(hits, limit, |h| match self.place_of(&h.file_path) {
            Place::First => 1.0,
            _ => WEIGHT,
        }))
    }
}

/// Weight of a hit in a file that people do not change, or that is there for tests.
const WEIGHT: f64 = 0.3;

/// A search is asked for so many times more hits than are wanted: one operation has
/// a dozen hits in the generated clients of three languages.
const WIDER: usize = 8;

/// The best `limit` hits by their score times their weight. Of hits that weigh the
/// same the order stays, so nothing changes where no file has a special role.
fn weighed(mut hits: Vec<Hit>, limit: usize, weight: impl Fn(&Hit) -> f64) -> Vec<Hit> {
    for hit in &mut hits {
        hit.score *= weight(hit);
    }
    hits.sort_by(|a, b| b.score.total_cmp(&a.score));
    hits.truncate(limit);
    hits
}

/// The symbols that one request can start from. A fixture starts none, and what is
/// generated or copied comes last, unless the request is about just that.
pub(crate) struct Starts<'a> {
    /// Read when the request has a name that no symbol has.
    members: OnceCell<Members>,
    roles: Roles,
    /// The words of the request, `getOrder` in two of them.
    words: HashSet<String>,
    /// The words as they are written: `orders.json`, `order_status`.
    written: HashSet<&'a str>,
    pub about_tests: bool,
    /// It speaks of a test: `the test of the cart fails`, `add a test for it`. Not `the cargo
    /// test filter`.
    pub means_a_test: bool,
}

impl<'a> Starts<'a> {
    pub fn new(store: &dyn GraphStore, task: &'a str) -> Result<Starts<'a>> {
        Ok(Starts::of(Roles::read(store)?, task))
    }

    fn of(roles: Roles, task: &'a str) -> Starts<'a> {
        let is_part = |c: char| c.is_alphanumeric() || matches!(c, '.' | '_' | '-');
        let words: HashSet<String> = split_words(task).into_iter().collect();
        Starts {
            members: OnceCell::new(),
            roles,
            about_tests: TESTS.iter().any(|w| words.contains(*w)),
            means_a_test: speaks_of_a_test(task),
            words,
            written: task
                .split(|c| !is_part(c))
                .map(|word| word.trim_end_matches('.'))
                .collect(),
        }
    }

    /// Of the symbols that a name of the request stands for, those it can start
    /// from: the ones that people write, when there are any. What only a generated
    /// client, a test or a fixture has is meant when the name is written `as_code`,
    /// and not when just a capital makes it one: `the Primary button`.
    pub fn keep(&self, as_code: bool, hits: &mut Vec<Hit>) {
        let place = |h: &Hit| match self.is_for_tests(h) {
            true => Place::ForTests,
            false => self.place(h),
        };
        let best = hits.iter().map(&place).min().unwrap_or_default();
        hits.retain(|h| {
            let is_data = matches!(h.kind.as_str(), kind::SECTION | kind::DOCUMENT);
            place(h) == best && (best == Place::First || as_code && !(best == Place::ForTests && is_data))
        });
    }

    /// A test, or what is only there for tests, in a request that speaks of none.
    pub fn is_for_tests(&self, h: &Hit) -> bool {
        h.is_test && !self.about_tests || self.is_beside_tests(h) || self.place(h) == Place::ForTests
    }

    /// What a hit of a search weighs as a start. A fixture weighs nothing.
    pub fn weight(&self, h: &Hit) -> f64 {
        match self.place(h) {
            Place::ForTests => 0.0,
            Place::First if !self.is_beside_tests(h) => 1.0,
            _ => WEIGHT,
        }
    }

    /// True for a story, or a list of data for tests, in a request that is not about
    /// tests. The symbols of a test itself are marked, and who asks weighs them.
    fn is_beside_tests(&self, h: &Hit) -> bool {
        !h.is_test && !self.about_tests && self.roles.of(&h.file_path) == Role::Test
    }

    /// The place of a hit, for a request that can be about files of its kind.
    fn place(&self, h: &Hit) -> Place {
        let is_wanted = match self.roles.of(&h.file_path) {
            Role::Code | Role::Test => true,
            Role::Fixture => self.names(ABOUT_FIXTURES),
            Role::Vendored => self.names(ABOUT_COPIES),
            Role::Generated | Role::Minified => self.names(ABOUT_GENERATED),
        };
        match is_wanted || self.names_file(&h.file_path) {
            true => Place::First,
            false => self.roles.place_of(&h.file_path),
        }
    }

    fn names(&self, words: &[&str]) -> bool {
        words.iter().any(|w| self.words.contains(*w))
    }

    /// True when the request has the name of the file: `orders.json`, `orders_pb2`.
    fn names_file(&self, path: &str) -> bool {
        let file = path.rsplit('/').next().unwrap_or(path);
        let stem = file.rsplit_once('.').map_or(file, |(stem, _)| stem);
        self.written.contains(file) || is_identifier(stem) && self.written.contains(stem)
    }

    /// The types with a field or a member of this name, and what describes the tables with
    /// such a column, when `called`, the symbols of that name, are none or only tests. Ask
    /// for a name that is written as code: a plain word says too little (`status`), and
    /// the name of a file is none (`orders.json`).
    pub fn that_have(&self, store: &dyn GraphStore, name: &str, called: &[Hit]) -> Result<Vec<Hit>> {
        let is_called = called.iter().any(|h| !h.is_test || self.about_tests);
        if is_called || name.contains('/') || lang_of(name).is_some() {
            return Ok(Vec::new());
        }
        let members = match self.members.get() {
            Some(members) => members,
            None => {
                let read = Members::read(store)?;
                self.members.get_or_init(|| read)
            }
        };
        members.starts(store, name)
    }
}

const TESTS: [&str; 3] = ["test", "tests", "spec"];

fn speaks_of_a_test(task: &str) -> bool {
    let words = split_words(task);
    let mut pairs = words.iter().zip(words.iter().skip(1));
    pairs.any(|(word, next)| TESTS.contains(&word.as_str()) && ["for", "of", "that"].contains(&next.as_str()))
}

const ABOUT_FIXTURES: &[&str] = &[
    "cassette",
    "cassettes",
    "fake",
    "fakes",
    "fixture",
    "fixtures",
    "golden",
    "goldens",
    "mock",
    "mocked",
    "mocks",
    "snapshot",
    "snapshots",
    "stub",
    "stubs",
    "testdata",
];
const ABOUT_COPIES: &[&str] = &["vendor", "vendored", "vendors"];
/// Not `generate`: a program generates reports too.
const ABOUT_GENERATED: &[&str] = &[
    "autogenerated",
    "codegen",
    "generated",
    "openapi",
    "proto",
    "protobuf",
    "protoc",
    "regenerate",
    "regenerated",
    "swagger",
];

/// True for a word that is written as code is: `order_status`, `Cart.total`, `getOrder`.
pub fn is_identifier(word: &str) -> bool {
    let mut letters = word.chars().zip(word.chars().skip(1));
    word.contains(|c: char| !c.is_alphanumeric()) || letters.any(|(a, b)| a.is_lowercase() && b.is_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(path: &str, score: f64) -> Hit {
        Hit {
            id: path.to_string(),
            name: "status".to_string(),
            qualified_name: path.to_string(),
            kind: kind::FUNCTION.to_string(),
            file_path: path.to_string(),
            service: String::new(),
            start_line: 1,
            end_line: 1,
            is_test: path.starts_with("tests/"),
            score,
        }
    }

    fn starts<'a>(task: &'a str, said: &[(&str, Role)]) -> Starts<'a> {
        let said = said.iter().map(|(path, role)| (path.to_string(), *role)).collect();
        Starts::of(Roles { said }, task)
    }

    const CODE: &str = "src/orders.ts";
    const CLIENT: &str = "src/client.ts";
    const COPY: &str = "web/vendor/widget.js";
    const FIXTURE: &str = "src/__fixtures__/orders.json";

    /// Which of the symbols at `paths` a request starts from when it has their name.
    fn kept(task: &str, as_code: bool, paths: &[&str]) -> Vec<String> {
        let mut hits: Vec<Hit> = paths.iter().map(|p| hit(p, 0.0)).collect();
        starts(task, &[(CLIENT, Role::Generated)]).keep(as_code, &mut hits);
        hits.into_iter().map(|h| h.file_path).collect()
    }

    #[test]
    fn a_name_starts_from_what_people_write() {
        let task = "why does the Status fail";
        for as_code in [true, false] {
            assert_eq!(kept(task, as_code, &[CLIENT, CODE, COPY, FIXTURE]), [CODE]);
        }
        // Only the client, a test or a fixture has it: a capital alone makes no name of it.
        for path in [CLIENT, "tests/orders.py", FIXTURE] {
            assert_eq!(kept(task, false, &[path]), [""; 0]);
            assert_eq!(kept(task, true, &[path]), [path]);
        }
        assert_eq!(kept("why does getStatus fail", true, &[CLIENT, FIXTURE]), [CLIENT]);
        assert_eq!(
            kept("test the Status", false, &["tests/orders.py"]),
            ["tests/orders.py"]
        );
    }

    #[test]
    fn a_story_is_no_start_by_a_capital() {
        let story = "src/Button.stories.tsx";
        assert_eq!(kept("add a Primary button", false, &[story]), [""; 0]);
        assert_eq!(kept("add a Primary button", false, &[story, CODE]), [CODE]);
        assert_eq!(kept("test the Primary button", false, &[story]), [story]);
    }

    #[test]
    fn a_key_in_a_fixture_is_no_start_even_when_it_is_written_as_code() {
        let mut key = hit(FIXTURE, 0.0);
        key.kind = kind::SECTION.to_string();
        let mut hits = vec![key.clone()];
        starts("rename refund_reason", &[]).keep(true, &mut hits);
        assert_eq!(hits, []);
        let mut hits = vec![key];
        starts("rename refund_reason in the fixtures", &[]).keep(true, &mut hits);
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn a_request_can_be_about_a_fixture_or_a_client() {
        assert_eq!(
            kept("add a Status to the fixture", false, &[CODE, FIXTURE]),
            [CODE, FIXTURE]
        );
        assert_eq!(kept("the Status in orders.json is old", false, &[FIXTURE]), [FIXTURE]);
        assert_eq!(kept("the Status of the orders is old", false, &[FIXTURE]), [""; 0]);
        assert_eq!(kept("the generated client has no Status", false, &[CLIENT]), [CLIENT]);
        assert_eq!(kept("the vendored widget has no Status", false, &[COPY]), [COPY]);
    }

    #[test]
    fn a_hit_weighs_by_what_its_file_is_for() {
        let weights = |task: &str| {
            let starts = starts(task, &[(CLIENT, Role::Generated)]);
            [CODE, CLIENT, COPY, FIXTURE, "src/Button.stories.tsx"].map(|path| starts.weight(&hit(path, 1.0)))
        };
        assert_eq!(weights("list the orders"), [1.0, WEIGHT, WEIGHT, 0.0, WEIGHT]);
        assert_eq!(
            weights("test the orders of the fixture"),
            [1.0, WEIGHT, WEIGHT, 1.0, 1.0]
        );
        assert_eq!(
            weights("the generated client lists no orders"),
            [1.0, 1.0, WEIGHT, 0.0, WEIGHT]
        );
    }

    #[test]
    fn what_a_program_wrote_weighs_less() {
        let hits = vec![hit(CLIENT, 9.0), hit(COPY, 8.0), hit(CODE, 4.0), hit("src/pay.ts", 4.0)];
        let roles = starts("", &[(CLIENT, Role::Generated)]).roles;
        let found = weighed(hits, 3, |h| match roles.place_of(&h.file_path) {
            Place::First => 1.0,
            _ => WEIGHT,
        });
        let paths: Vec<&str> = found.iter().map(|h| h.file_path.as_str()).collect();
        assert_eq!(paths, [CODE, "src/pay.ts", CLIENT]);
    }

    #[test]
    fn a_table_is_what_it_is_in_whatever_file() {
        let roles = Roles::default();
        let node = |label, path: &str| NodeRec {
            file_path: path.to_string(),
            ..NodeRec::bare("id", label, "orders", "orders", "")
        };
        let path = "db/generated/schema.sql";
        assert_eq!(roles.place(&node(NodeLabel::DbTable, path)), Place::First);
        assert_eq!(roles.place(&node(NodeLabel::Symbol, path)), Place::SecondHand);
        assert_eq!(roles.place(&node(NodeLabel::File, FIXTURE)), Place::ForTests);
    }
}
