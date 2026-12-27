//! Which commits Argus adds to a request on its own. Every commit has words such as `changed`, and
//! most share some word with any request, so one that has a word of it can be about something else.

use crate::history;
use argus_core::{file_id, MemoryRec};
use argus_retrieve::names::clean_target;
use argus_retrieve::said::Said;
use argus_retrieve::{Seed, StartingPoints};
use std::collections::HashSet;

/// Commits added to one request at most, beside those that it names. Those behind the best two are
/// mostly about other files than the ones that the request needs.
pub(crate) const MOST_COMMITS: usize = 2;

/// A commit that changed more files than this says little about any one of them.
const WIDE: usize = 20;

/// Telling words of a request that are enough when a commit has them too.
const ENOUGH: usize = 2;

/// As git shortens a hash.
const SHORT_HASH: usize = 7;

pub(crate) fn is_commit(fact: &MemoryRec) -> bool {
    fact.source == history::SOURCE
}

/// What a request is about, to be compared with what a commit changed.
pub(crate) struct Request<'a> {
    /// Its words that can be a hash, in small letters.
    hashes: Vec<String>,
    /// The pull requests and issues that it names.
    numbers: Vec<&'a str>,
    /// The paths in it and the words that can be the name of a file, ...
    paths: Vec<String>,
    /// ... whether it has a path, also one that names no file (a route, a date, a folder), ...
    has_path: bool,
    /// ... and what it says beside its paths: their folders stand in the files of many commits.
    said: Said,
    /// Beside its numbers it says enough to be about more than the commit of one.
    says_more: bool,
    /// It names what it is about: a file, a function or the like, or a commit.
    names_it: bool,
    /// The files that it names and those of the code that it names, by their ids.
    files: HashSet<String>,
    /// Those that the search found for it, which count only where it names nothing.
    found: HashSet<String>,
}

impl<'a> Request<'a> {
    pub fn new(text: &'a str, start: &StartingPoints) -> Request<'a> {
        let said = text.split_whitespace().filter(|word| !word.contains("://"));
        let (paths, rest): (Vec<&str>, Vec<&str>) = said.partition(|word| is_path(word));
        // Between other letters than ASCII too: Japanese puts no space behind a hash.
        let words = text.split(|c: char| !c.is_ascii_alphanumeric());
        let hashes = words.filter(|word| is_hash(word)).map(str::to_lowercase).collect();
        let (named, found): (Vec<&Seed>, Vec<&Seed>) = start.seeds.iter().partition(|seed| seed.exact);
        let file_of = |seed: &Seed| file_id(&seed.hit.file_path);
        let files = start.files.iter().map(|path| file_id(path));
        let files: HashSet<String> = files.chain(named.into_iter().map(file_of)).collect();
        // `requirements.txt` has no language. Whether a commit changed such a file is seen later.
        let maybe_files = rest.iter().filter(|word| has_ending(word));
        let beside = rest.join(" ");
        let without_numbers = beside.replace(|c: char| c.is_ascii_digit(), " ");
        Request {
            hashes,
            numbers: numbers(text, false).collect(),
            paths: paths
                .iter()
                .chain(maybe_files)
                .flat_map(|path| spellings(path))
                .collect(),
            has_path: !paths.is_empty(),
            said: Said::new(&beside),
            says_more: Said::new(&without_numbers).how_many() >= ENOUGH,
            names_it: !files.is_empty()
                || paths.iter().any(|path| is_file(path))
                || text.split_whitespace().any(is_only_a_hash),
            files,
            found: found.into_iter().map(file_of).collect(),
        }
    }

    /// Whether the request is about what this commit changed: it names the commit, or it starts from
    /// a file of the commit, or it says what the title and the files of the commit say.
    pub fn is_about(&self, commit: &MemoryRec) -> bool {
        let change = Change::of(commit);
        let is_meant = |id: &String| self.files.contains(id) || !self.names_it && self.found.contains(id);
        let changed_one = || commit.links.iter().any(is_meant);
        // The graph does not have every file.
        let names_one = || self.has_file_of(&change);
        let is_wide = change.files.len() + change.more > WIDE || commit.links.len() > WIDE;
        self.names(commit) || !is_wide && (changed_one() || names_one() || self.says_the_same_as(&change))
    }

    /// Whether the commit changed a file that the request names.
    pub fn has_file_in(&self, commit: &MemoryRec) -> bool {
        commit.links.iter().any(|id| self.files.contains(id)) || self.has_file_of(&Change::of(commit))
    }

    fn says_the_same_as(&self, change: &Change) -> bool {
        // Its only word is enough too, but beside a name it is not all that the request says.
        let enough = if self.names_it || self.has_path {
            ENOUGH
        } else {
            self.said.how_many().clamp(1, ENOUGH)
        };
        let mut text = merged_branch(change.title).unwrap_or(change.title).to_string();
        for file in &change.files {
            // Without its ending: every migration ends in `sql`.
            text += " ";
            text += file.rsplit_once('.').map_or(file, |(name, _)| name);
        }
        self.said.count(&text) >= enough
    }

    /// Whether the title of a commit says most of what the request says.
    pub fn is_mostly_said_by(&self, commit: &MemoryRec) -> bool {
        let title = Change::of(commit).title;
        let count = self.said.count(merged_branch(title).unwrap_or(title));
        count >= ENOUGH && 2 * count > self.said.how_many()
    }

    /// Whether it may name a commit.
    pub fn may_name_one(&self) -> bool {
        !self.hashes.is_empty() || !self.numbers.is_empty()
    }

    /// Those of the commits that it names. Then it is about them, and not about what the search found
    /// for a word such as `change`.
    pub fn take_named(&mut self, commits: Vec<MemoryRec>) -> Vec<MemoryRec> {
        let named: Vec<MemoryRec> = commits.into_iter().filter(|commit| self.names(commit)).collect();
        // `Order #12 is lost` is about more than #12.
        self.names_it |= !self.says_more && !named.is_empty() || named.iter().any(|commit| self.has_hash_of(commit));
        named
    }

    /// `Cargo.lock` and `docs.rs` name a file when one of these commits changed one of that name.
    pub fn take_files(&mut self, facts: &[MemoryRec]) {
        self.names_it |= facts
            .iter()
            .any(|fact| is_commit(fact) && self.has_file_of(&Change::of(fact)));
    }

    fn has_file_of(&self, change: &Change) -> bool {
        let is_named = |file: &&str| self.paths.iter().any(|path| is_end_of(path, file));
        change.files.iter().any(is_named)
    }

    /// `revert 55bd55c`, or `what did #4578 change` for `Merge pull request #4578 from ...`.
    pub fn names(&self, fact: &MemoryRec) -> bool {
        is_commit(fact) && (self.has_hash_of(fact) || self.has_number_of(fact))
    }

    fn has_hash_of(&self, fact: &MemoryRec) -> bool {
        // The key has the first letters of the hash.
        let Some(hash) = fact.key.strip_prefix("commit:") else {
            return false;
        };
        self.hashes
            .iter()
            .any(|word| hash.starts_with(word.as_str()) || word.starts_with(hash))
    }

    fn has_number_of(&self, fact: &MemoryRec) -> bool {
        numbers(Change::of(fact).title, true).any(|number| self.numbers.contains(&number))
    }
}

/// What the text of a commit says of it: `Commit 55bd55c on 2026-12-11: Hours (changed a.rs, b.rs and
/// 22 more)`.
#[derive(Debug, PartialEq)]
struct Change<'a> {
    title: &'a str,
    /// The files that it names, ...
    files: Vec<&'a str>,
    /// ... and how many more it counts.
    more: usize,
}

impl<'a> Change<'a> {
    fn of(commit: &'a MemoryRec) -> Change<'a> {
        let text = commit.text.as_str();
        let own = text.split_once(": ").map_or(text, |(_, own)| own);
        // A title can say ` (changed ` too.
        let (title, files) = own.rsplit_once(" (changed ").unwrap_or((own, ""));
        let files = files.strip_suffix(')').unwrap_or(files);
        let counted = files.strip_suffix(" more").and_then(|files| files.rsplit_once(" and "));
        let counted = counted.and_then(|(files, more)| Some((files, more.parse().ok()?)));
        let (files, more) = counted.unwrap_or((files, 0));
        Change {
            title,
            files: files.split(", ").filter(|file| !file.is_empty()).collect(),
            more,
        }
    }
}

/// `hooks/init.rs` and `init.rs` of `src/hooks/init.rs`, in small or capital letters, and
/// `/app/src/hooks/init.rs`: elsewhere the project can lie in another folder.
fn is_end_of(path: &str, file: &str) -> bool {
    let is_end = |end: &str, whole: &str| {
        let at = whole.len().checked_sub(end.len());
        let parts = at.and_then(|at| whole.split_at_checked(at));
        parts.is_some_and(|(folders, last)| {
            last.eq_ignore_ascii_case(end) && (folders.is_empty() || folders.ends_with('/'))
        })
    };
    is_end(path, file) || path.starts_with('/') && file.contains('/') && is_end(file, path)
}

/// A sign at the end of a word is no part of the name in it: `cd.yml?`, `(cd.yml)`, `**cd.yml**`.
fn is_sign(c: char) -> bool {
    !c.is_alphanumeric()
}

/// The path that a word is, with and without the signs before it: a name can begin with one, as
/// `_build.yml` and `[slug].astro` do.
fn spellings(word: &str) -> [String; 2] {
    let word = word.trim_end_matches(is_sign);
    let bare = word.trim_start_matches(|c| is_sign(c) && !"./_".contains(c));
    [word, bare].map(|path| clean_target(path).text)
}

/// Whether a path ends as the name of a file does: not `/books/{id}/return`, `2026/12/16` and `src/cmds/git`.
fn has_ending(path: &str) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.trim_matches(is_sign).contains('.')
}

/// Whether a path is one of a file, also where nothing has such a file. `docs.rs`, `mint.pl` and
/// `9 a.m.` have no folder and can be something else.
fn is_file(path: &str) -> bool {
    let ending = path.trim_matches(is_sign).rsplit('.').next().unwrap_or_default();
    has_ending(path) && (path.contains(['/', '\\']) || !["rs", "pl", "m"].contains(&ending))
}

fn is_hash(word: &str) -> bool {
    word.len() >= SHORT_HASH && word.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Whether a word can only be a hash, also where Argus has no such commit. `10002345` is rather the
/// number of an order, `#3b82f680` a colour, `550e8400-e29b-41d4-a716-446655440000` has parts that look
/// like one, and a trace has a longer number.
fn is_only_a_hash(word: &str) -> bool {
    let word = word.trim_matches(|c: char| !c.is_ascii_alphanumeric() && !"#-:".contains(c));
    let digits = word.bytes().filter(u8::is_ascii_digit).count();
    is_hash(word)
        && matches!(word.len(), SHORT_HASH..=12 | 40)
        && (1..word.len()).contains(&digits)
        && !word.eq_ignore_ascii_case("ed25519")
}

/// `src/hooks/init.rs`, `src/cmds/git` and `init.rs:12`, not `login/logout` and `Node.js`.
fn is_path(word: &str) -> bool {
    let word = word.trim_matches(is_sign);
    if let Some((folders, name)) = word.rsplit_once(['/', '\\']) {
        return name.contains('.') || folders.contains(['/', '\\']);
    }
    let is_product = |name: &str| name.ends_with(".js") && name.starts_with(char::is_uppercase);
    word.split(|c: char| !c.is_ascii_alphanumeric() && !"._-".contains(c))
        .any(|name| argus_index::lang_of(name).is_some() && !is_product(name))
}

/// The branch in a title that git or GitHub wrote: `Merge pull request #4578 from someone/fix-hours`,
/// `Merge branch 'fix-hours' of github.com:someone/shop`. The rest of it says nothing of the change,
/// and neither does the name `main`.
fn merged_branch(title: &str) -> Option<&str> {
    let branch = match title.strip_prefix("Merge pull request #") {
        Some(rest) => rest.split_once('/')?.1,
        None => {
            let by_git = ["Merge branch", "Merge remote-tracking branch"];
            let rest = by_git.iter().find_map(|start| title.strip_prefix(start))?;
            rest.split('\'').nth(1)?
        }
    };
    let name = branch.strip_prefix("origin/").unwrap_or(branch);
    Some(if ["main", "master"].contains(&name) { "" } else { name })
}

/// The pull requests and issues that a text names: `4578` of `#4578` and `PR#4578`. None of `#3b82f6`,
/// `&#9;`, `C#12` and `other/theme#15`. `#2` is mostly a point of a list, and `#333` or `#000000` a
/// colour: such a number counts only in brackets or behind a word such as `PR`, but any in the title
/// of a commit: `Fixes #7: hours`.
fn numbers(text: &str, is_title: bool) -> impl Iterator<Item = &str> {
    text.match_indices('#').filter_map(move |(at, _)| {
        let (before, after) = (&text[..at], &text[at + 1..]);
        let number = after.split(|c: char| !c.is_ascii_alphanumeric()).next()?;
        let joined = before.rsplit(char::is_whitespace).next()?;
        let is_other = joined.contains(['&', '/']) || joined.ends_with(['C', 'c']);
        if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) || is_other {
            return None;
        }
        let word = before
            .trim_end()
            .rsplit(|c: char| !c.is_ascii_alphanumeric())
            .next()?
            .to_lowercase();
        let is_said = ["pr", "mr", "gh", "issue", "request"].contains(&word.trim_end_matches('s'));
        let is_one_digit = number.bytes().all(|b| b == number.as_bytes()[0]);
        let is_vague = is_one_digit && matches!(number.len(), 1 | 3 | 6);
        (!is_vague || is_title || is_said || joined.ends_with('(')).then_some(number)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn commit(text: &str) -> MemoryRec {
        MemoryRec {
            source: history::SOURCE.into(),
            key: "commit:55bd55c9a1b2".into(),
            text: format!("Commit 55bd55c on 2026-12-11: {text}"),
            ..MemoryRec::default()
        }
    }

    fn says_the_same(request: &str, text: &str) -> bool {
        Request::new(request, &StartingPoints::default()).says_the_same_as(&Change::of(&commit(text)))
    }

    #[test]
    fn two_telling_words_are_enough_or_the_only_one() {
        let pickup = "Change the text of the pickup mail";
        assert!(says_the_same(
            pickup,
            "Mails say where to pick a book up (changed mailer/src/pickupMail.ts)"
        ));
        assert!(!says_the_same(
            pickup,
            "Opening hours in the mail (changed db/005_hours.sql)"
        ));
        assert!(says_the_same("Change the mailer", "Mailers wait for the queue"));
        assert!(!says_the_same(
            "Change it, and commit the change",
            "Change the code (changed a.py)"
        ));
    }

    #[test]
    fn a_path_tells_nothing_and_one_word_beside_it_is_not_enough() {
        let crash = "The crash of a hook (changed src/hooks/init.rs, src/cmds/git.rs)";
        for request in [
            "Explain `src/hooks/run.rs`.",
            "Fix the crash in src/cmds/js/run",
            "Fix src\\hooks\\run.rs:12",
            "Explain hooks.rs:12",
            "「hooks.rs」を説明して",
            "Fix https://example.test/hooks/crash",
        ] {
            assert!(!says_the_same(request, crash), "{request}");
        }
        for request in [
            "Fix the crash of the hook in src/cmds/js/run.rs",
            // No path: two words with a stroke between them.
            "Make crash/hook quicker",
        ] {
            assert!(says_the_same(request, crash), "{request}");
        }
        assert!(says_the_same(
            "Use Node.js 24",
            "Build with Node.js 22 (changed Dockerfile)"
        ));
        // Every migration ends in `sql`.
        let migration = "Opening hours (changed db/migrations/005_hours.sql)";
        assert!(!says_the_same("Add a sql migration for the members", migration));
    }

    #[test]
    fn of_the_title_of_a_merge_only_the_branch_tells_something() {
        for title in [
            "Merge pull request #45 from acme/fix-hours",
            "Merge branch 'fix-hours' of github.com:acme/shop",
            "Merge remote-tracking branch 'origin/fix-hours' into acme",
        ] {
            let title = format!("{title} (changed db/005.sql)");
            assert!(says_the_same("Fix the hours", &title), "{title}");
            for request in ["Request the shop of acme", "Track the origin", "Link to github.com"] {
                assert!(!says_the_same(request, &title), "{request}: {title}");
            }
        }
        let pull = "Merge branch 'main' of github.com:acme/shop (changed a.py)";
        assert!(!says_the_same("Explain main", pull));
        assert!(says_the_same(
            "Merge the carts",
            "Merge the user's carts (changed a.py)"
        ));
    }

    #[test]
    fn a_number_names_a_pull_request_and_not_a_colour() {
        let numbers = |text| numbers(text, false).collect::<Vec<_>>();
        assert_eq!(numbers("Revert #4578, PR#31 and pull request #7"), ["4578", "31", "7"]);
        assert_eq!(
            numbers("Hours (#3)\nMerge pull request #333 from acme/hours"),
            ["3", "333"]
        );
        assert_eq!(numbers("PR#31を元に戻して"), ["31"]);
        assert_eq!(numbers("What did #22 and #4444 change?"), ["22", "4444"]);
        for none in [
            "#3b82f6 #10b981 #fff",
            "&#10; C#12 other/theme#15 https://example.test/issues/7#comment-1",
            "do #2 first",
            "in #333 and #000000",
            "# 12 of #",
        ] {
            assert!(numbers(none).is_empty(), "{none}");
        }
        // In the title of a commit it needs no word before it.
        let fixes = commit("Fixes #7: hours (changed a.py)");
        let names = |request| Request::new(request, &StartingPoints::default()).names(&fixes);
        assert!(names("What did PR #7 change?") && !names("What did #7 change?"));
    }

    #[test]
    fn a_hash_names_a_commit_in_any_length_from_seven_letters_on() {
        let commit = commit("Two (changed twice) (#45) (changed a.py)");
        let names = |request| Request::new(request, &StartingPoints::default()).names(&commit);
        assert!(names("Revert 55BD55C"));
        assert!(names("55bd55c9a1b23f00aa8a9e5dbf1a0c4d5e6f7a8bを元に戻して"));
        assert!(names("What did #45 change?"));
        assert!(!names("Revert 55bd55") && !names("Revert 55bd55d") && !names("What did #4 or #450 change?"));
        let fact = MemoryRec {
            source: "cli".into(),
            ..commit.clone()
        };
        assert!(!Request::new("Revert 55bd55c", &StartingPoints::default()).names(&fact));
    }

    #[test]
    fn a_commit_tells_its_title_and_its_files() {
        for (text, title, files, more) in [
            ("Hours", "Hours", vec![], 0),
            (
                "Two (changed twice) (changed a.py)",
                "Two (changed twice)",
                vec!["a.py"],
                0,
            ),
            (
                "fix: hours (changed a.py, b/c.py and 292 more)",
                "fix: hours",
                vec!["a.py", "b/c.py"],
                292,
            ),
            ("This and some more)", "This and some more)", vec![], 0),
        ] {
            assert_eq!(Change::of(&commit(text)), Change { title, files, more });
        }
    }

    #[test]
    fn a_file_that_the_graph_does_not_have_is_found_by_its_name() {
        let is_about = |request: &str, files: &str| {
            let commit = commit(&format!("Two at once (changed {files})"));
            Request::new(request, &StartingPoints::default()).is_about(&commit)
        };
        for request in [
            "Explain .github/workflows/cd.yml",
            "Explain workflows/cd.yml:12",
            "Explain `cd.yml`",
            "What is wrong in .github/workflows/cd.yml?",
            "Explain **CD.yml** (cd.yml).",
            "/app/.github/workflows/cd.yml:12:5 fails",
        ] {
            assert!(is_about(request, ".github/workflows/cd.yml, a.py"), "{request}");
            assert!(!is_about(request, ".github/workflows/ci.yml, cd/a.py"), "{request}");
            assert!(
                !is_about(request, "a.py, .github/workflows/cd.yml and 19 more"),
                "{request}"
            );
        }
        assert!(!is_about("Explain docs/README.md", "README.md"));
        // One that no language has, and one that begins with a sign.
        assert!(is_about("Pin flask in requirements.txt.", "requirements.txt"));
        assert!(is_about("Explain _build.yml.", ".github/workflows/_build.yml"));
    }

    #[test]
    fn a_route_a_date_and_a_part_of_a_long_number_name_nothing() {
        let names_it = |request| Request::new(request, &StartingPoints::default()).names_it;
        for request in [
            "Explain src/hooks/run.rs",
            "Explain (release.yml).",
            "Revert 1234abc.",
            "What did (1234abc) change?",
        ] {
            assert!(names_it(request), "{request}");
        }
        for request in [
            "POST /books/{id}/return returns 500",
            "Show the slip on 2026/12/16 at 9 a.m.",
            "Link to docs.rs",
            "Order 550e8400-e29b-41d4-a716-446655440000 is lost",
            "Make it #3b82f680 and sign it with Ed25519",
        ] {
            assert!(!names_it(request), "{request}");
        }
    }
}
