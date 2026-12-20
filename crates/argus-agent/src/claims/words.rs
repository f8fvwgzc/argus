//! Looking for many words in a long text at once: each piece is read one time,
//! however many words are asked for.

use std::collections::{HashMap, HashSet};

/// What stands between a thing and a name of it: `basket.total`, `pay::total`.
const JOINS: [&[u8]; 6] = [b".", b"::", b"->", b"?.", b"!.", b"#"];

pub(super) fn is_word_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

/// The words of `text`: runs of letters, digits and `_`.
pub(super) fn words(text: &str) -> impl Iterator<Item = &str> {
    text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
        .filter(|w| !w.is_empty())
}

/// Whole words, and pairs of words like `basket.total`, in a text that comes in
/// pieces.
#[derive(Default)]
pub(super) struct Words {
    /// The wanted words, each with its number and whether it was seen.
    at: HashMap<Vec<u8>, (usize, bool)>,
    /// The wanted pairs, as the numbers of their words, and the words they begin with.
    pairs: HashMap<(usize, usize), bool>,
    begin: HashSet<usize>,
    missing: usize,
    longest: usize,
    /// First bytes of the wanted words: most words of a text are ruled out by theirs.
    first: Vec<bool>,
    /// The start of a word that a piece ended in.
    part: Vec<u8>,
    /// The last word, when a wanted pair begins with it, and the marks after it.
    before: Option<usize>,
    marks: Vec<u8>,
}

impl Words {
    pub(super) fn new<'a>(
        wanted: impl IntoIterator<Item = &'a str>,
        pairs: impl IntoIterator<Item = (&'a str, &'a str)>,
    ) -> Words {
        let mut words = Words {
            first: vec![false; 256],
            ..Words::default()
        };
        for word in wanted {
            words.want(word);
        }
        for (of, name) in pairs {
            let pair = (words.want(of), words.want(name));
            words.pairs.insert(pair, false);
            words.begin.insert(pair.0);
        }
        words.missing = words.at.len() + words.pairs.len();
        words
    }

    /// The number of a word, which is wanted from now on.
    fn want(&mut self, word: &str) -> usize {
        if let Some(first) = word.bytes().next() {
            self.first[first as usize] = true;
        }
        self.longest = self.longest.max(word.len());
        let next = self.at.len();
        self.at.entry(word.as_bytes().to_vec()).or_insert((next, false)).0
    }

    pub(super) fn found(&self, word: &str) -> bool {
        self.at.get(word.as_bytes()).is_some_and(|(_, found)| *found)
    }

    /// True when `of.name` stood somewhere, or `of::name` and the like.
    pub(super) fn found_pair(&self, of: &str, name: &str) -> bool {
        let number = |word: &str| self.at.get(word.as_bytes()).map(|(number, _)| *number);
        let pair = number(of).zip(number(name));
        pair.is_some_and(|pair| self.pairs.get(&pair) == Some(&true))
    }

    pub(super) fn all_found(&self) -> bool {
        self.missing == 0
    }

    fn word(&mut self, word: &[u8]) {
        let before = self.before.take().filter(|_| JOINS.contains(&self.marks.as_slice()));
        self.marks.clear();
        if word.len() > self.longest || !self.first[word[0] as usize] {
            return;
        }
        let Some((number, found)) = self.at.get_mut(word) else {
            return;
        };
        self.missing -= usize::from(!*found);
        *found = true;
        let number = *number;
        if let Some(found) = before.and_then(|before| self.pairs.get_mut(&(before, number))) {
            self.missing -= usize::from(!*found);
            *found = true;
        }
        self.before = Some(number).filter(|number| self.begin.contains(number));
    }

    /// The marks after a word, as many as it takes to know them.
    fn between(&mut self, marks: &[u8]) {
        if self.before.is_some() {
            let room = 3 - self.marks.len();
            self.marks.extend_from_slice(&marks[..marks.len().min(room)]);
        }
    }

    /// The next piece of a text. It may end inside a word.
    pub(super) fn read(&mut self, piece: &[u8]) {
        let mut rest = piece;
        if !self.part.is_empty() {
            let end = rest.iter().position(|b| !is_word_byte(*b)).unwrap_or(rest.len());
            self.keep(&rest[..end]);
            rest = &rest[end..];
            if rest.is_empty() {
                return;
            }
            self.end_word();
        }
        while let Some(from) = rest.iter().position(|b| is_word_byte(*b)) {
            self.between(&rest[..from]);
            rest = &rest[from..];
            match rest.iter().position(|b| !is_word_byte(*b)) {
                Some(end) => {
                    self.word(&rest[..end]);
                    rest = &rest[end..];
                }
                None => {
                    self.keep(rest);
                    return;
                }
            }
        }
        self.between(rest);
    }

    /// Keep a part of a word; what is too long to be a wanted one stays short
    /// enough for memory and too long to match.
    fn keep(&mut self, more: &[u8]) {
        let room = (self.longest + 1).saturating_sub(self.part.len());
        self.part.extend_from_slice(&more[..more.len().min(room)]);
    }

    fn end_word(&mut self) {
        let part = std::mem::take(&mut self.part);
        if !part.is_empty() {
            self.word(&part);
        }
    }

    /// The text is over: so is its last word, and nothing is joined to it.
    pub(super) fn end(&mut self) {
        self.end_word();
        self.before = None;
        self.marks.clear();
    }
}

/// What a byte is when names are compared loosely: 0 is left out.
const SQUASHED: [u8; 256] = {
    let mut table = [0; 256];
    let mut b = 0;
    while b < 256 {
        table[b] = match b as u8 {
            b'_' | b'-' | 0 => 0,
            byte if byte.is_ascii() => byte.to_ascii_lowercase(),
            _ => b' ',
        };
        b += 1;
    }
    table
};

/// `text` as it is compared loosely: small letters, without `_` and `-`.
/// `getUser`, `get_user`, `GET_USER` and `get-user` are then the same.
pub(super) fn squash(text: &[u8]) -> String {
    let bytes = text.iter().map(|b| SQUASHED[*b as usize]).filter(|b| *b != 0).collect();
    // Always ASCII, so it is always a text.
    String::from_utf8(bytes).unwrap_or_default()
}

/// The beginnings of a name that the code may put together with the rest:
/// `SHOP_FEATURE_` of `SHOP_FEATURE_RESTORE`, for `f"SHOP_FEATURE_{name}"`.
/// At least two words of it: one, as in `f"user_{id}"`, is in nearly every
/// code, and excused up to half of the names that were invented for a trial.
fn beginnings(name: &str) -> impl Iterator<Item = &str> {
    let ends = name.match_indices('_').map(|(i, _)| &name[..=i]);
    ends.filter(move |start| start.len() < name.len() && start.split('_').filter(|w| !w.is_empty()).count() > 1)
}

/// Names in any spelling, also as a part of a longer name, in a text that
/// comes in pieces.
pub(super) struct Loose {
    /// Words that are only the beginning of a name: they end with `_`.
    starts: Words,
    missing: HashSet<String>,
    found: HashSet<String>,
    longest: usize,
    /// The end of what was read, squashed: a name may begin there.
    text: String,
}

impl Loose {
    pub(super) fn new<'a>(wanted: impl IntoIterator<Item = &'a str>) -> Loose {
        let wanted: Vec<&str> = wanted.into_iter().collect();
        let missing: HashSet<String> = wanted
            .iter()
            .map(|w| squash(w.as_bytes()))
            .filter(|w| !w.is_empty())
            .collect();
        Loose {
            starts: Words::new(wanted.into_iter().flat_map(beginnings), []),
            longest: missing.iter().map(String::len).max().unwrap_or(0),
            missing,
            found: HashSet::new(),
            text: String::new(),
        }
    }

    pub(super) fn found(&self, name: &str) -> bool {
        self.found.contains(&squash(name.as_bytes())) || beginnings(name).any(|start| self.starts.found(start))
    }

    pub(super) fn all_found(&self) -> bool {
        self.missing.is_empty()
    }

    pub(super) fn read(&mut self, piece: &[u8]) {
        self.starts.read(piece);
        self.text.push_str(&squash(piece));
        let (text, found) = (&self.text, &mut self.found);
        self.missing.retain(|name| {
            let here = text.contains(name.as_str());
            if here {
                found.insert(name.clone());
            }
            !here
        });
        // Squashed text is ASCII: it can be cut anywhere.
        let keep = self.text.len().saturating_sub(self.longest);
        self.text.drain(..keep);
    }

    /// The text is over: no name goes on into the next one.
    pub(super) fn end(&mut self) {
        self.starts.end();
        self.text.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn whole_words_are_found_wherever_a_piece_ends() {
        let text = "pub struct Basket;\nfn total_sum(b: &Basket) { b.total() }\nnot_total xtotal";
        for size in 1..text.len() {
            let mut words = Words::new(["Basket", "total_sum", "total", "not", "Total", "rice"], []);
            for piece in text.as_bytes().chunks(size) {
                words.read(piece);
            }
            words.end();
            for name in ["Basket", "total_sum", "total"] {
                assert!(words.found(name), "{name} {size}");
            }
            for missing in ["not", "Total", "rice", "never asked"] {
                assert!(!words.found(missing), "{missing} {size}");
            }
            assert!(!words.all_found());
        }
        let mut words = Words::new(["total"], []);
        words.read(b"total");
        assert!(!words.all_found(), "the word may go on");
        words.end();
        assert!(words.all_found());
        // A very long word is not kept, and is no match.
        let mut words = Words::new(["aaaa"], []);
        words.read(&[b'a'; 9000]);
        words.read(b"a");
        assert!(words.part.len() <= 5);
        words.end();
        assert!(!words.all_found());
    }

    #[test]
    fn two_words_are_a_pair_only_when_they_are_joined() {
        let text = "a.total; pay::total(x)?.sum p->total, user ?. name b..total a. total pay total.pay.sum";
        let pairs = [
            ("a", "total", true),
            ("pay", "total", true),
            ("pay", "sum", true),
            ("p", "total", true),
            ("user", "name", false),
            ("b", "total", false),
            ("total", "sum", false),
            ("x", "sum", false),
            ("sum", "pay", false),
        ];
        for size in 1..text.len() {
            let mut words = Words::new([], pairs.iter().map(|(of, name, _)| (*of, *name)));
            for piece in text.as_bytes().chunks(size) {
                words.read(piece);
            }
            words.end();
            for (of, name, there) in pairs {
                assert_eq!(words.found_pair(of, name), there, "{of} {name} {size}");
            }
        }
        let mut words = Words::new([], [("a", "b")]);
        words.read(b"a.");
        words.end();
        words.read(b"b");
        words.end();
        assert!(!words.all_found(), "two texts are not one");
    }

    #[test]
    fn other_spellings_and_parts_are_found_loosely() {
        let text = "\"requestChanges\": get-user-by-id, MAX_OLD\u{e9}SIZE";
        for size in 1..text.len() {
            let mut loose = Loose::new(["request_changes", "get_user", "GetUserById", "max_old_size", "nothing"]);
            for piece in text.as_bytes().chunks(size) {
                loose.read(piece);
            }
            for name in ["request_changes", "get_user", "GetUserById"] {
                assert!(loose.found(name), "{name} {size}");
            }
            assert!(!loose.found("max_old_size") && !loose.found("nothing") && !loose.all_found());
        }
        // Two texts are not one.
        let mut loose = Loose::new(["get_user"]);
        loose.read(b"get_");
        loose.end();
        loose.read(b"user");
        assert!(!loose.all_found());
    }
}
