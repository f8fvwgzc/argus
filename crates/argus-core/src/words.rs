//! English words: the ones that say nothing about what a text is about, and the
//! stem that the forms of a word have in common.

/// Words that only hold a sentence together.
pub const FUNCTION_WORDS: &[&str] = &[
    "the", "and", "for", "with", "that", "this", "from", "into", "when", "should", "not", "are", "can", "all", "any",
];

/// Words of a task description that name the work, not the code it is done
/// on: `fix the bug in ...`, `add support for ...`.
pub const TASK_WORDS: &[&str] = &[
    "add",
    "fix",
    "update",
    "change",
    "make",
    "new",
    "bug",
    "feature",
    "implement",
    "support",
    "need",
    "use",
];

/// More words of a sentence, for a text whose words are counted one by one.
const MORE_FUNCTION_WORDS: &[&str] = &[
    "about",
    "after",
    "again",
    "also",
    "always",
    "another",
    "back",
    "because",
    "been",
    "before",
    "being",
    "between",
    "both",
    "but",
    "could",
    "did",
    "does",
    "doing",
    "done",
    "each",
    "else",
    "even",
    "every",
    "few",
    "first",
    "get",
    "gets",
    "give",
    "given",
    "goes",
    "going",
    "good",
    "had",
    "has",
    "have",
    "having",
    "her",
    "here",
    "his",
    "how",
    "however",
    "its",
    "just",
    "keep",
    "last",
    "less",
    "let",
    "like",
    "look",
    "many",
    "may",
    "might",
    "more",
    "most",
    "much",
    "must",
    "never",
    "next",
    "nor",
    "now",
    "off",
    "often",
    "once",
    "one",
    "only",
    "other",
    "our",
    "out",
    "over",
    "own",
    "part",
    "please",
    "put",
    "same",
    "see",
    "set",
    "she",
    "since",
    "some",
    "something",
    "still",
    "such",
    "take",
    "than",
    "thanks",
    "their",
    "them",
    "then",
    "there",
    "these",
    "they",
    "thing",
    "those",
    "through",
    "too",
    "two",
    "under",
    "until",
    "upon",
    "very",
    "want",
    "was",
    "way",
    "well",
    "were",
    "what",
    "where",
    "which",
    "while",
    "who",
    "whose",
    "why",
    "will",
    "without",
    "would",
    "yes",
    "yet",
    "you",
    "your",
];

/// Whether a word (in small letters) only holds a sentence together.
pub fn is_function_word(word: &str) -> bool {
    FUNCTION_WORDS.contains(&word) || MORE_FUNCTION_WORDS.binary_search(&word).is_ok()
}

/// The stem of an English word in small letters, after M. F. Porter ("An algorithm
/// for suffix stripping", 1980): `renew` for `renews`, `renewed` and `renewing`.
/// Words with other letters than a to z stay as they are, and short ones too.
pub fn stem(word: &str) -> String {
    if word.len() < 3 || !word.bytes().all(|b| b.is_ascii_lowercase()) {
        return word.to_string();
    }
    let mut w = Word(word.as_bytes().to_vec());
    w.plurals();
    w.past_and_progressive();
    if w.0.ends_with(b"y") && w.has_vowel(w.0.len() - 1) {
        w.swap(1, "i");
    }
    w.replace_first(&LONG_ENDINGS, 0);
    w.replace_first(&SHORT_ENDINGS, 0);
    w.last_endings();
    w.silent_letters();
    String::from_utf8(w.0).unwrap_or_else(|_| word.to_string())
}

/// Endings and what stands in their place, the longest of a kind first.
const LONG_ENDINGS: [(&str, &str); 21] = [
    ("ational", "ate"),
    ("ization", "ize"),
    ("iveness", "ive"),
    ("fulness", "ful"),
    ("ousness", "ous"),
    ("tional", "tion"),
    ("biliti", "ble"),
    ("entli", "ent"),
    ("ousli", "ous"),
    ("ation", "ate"),
    ("alism", "al"),
    ("aliti", "al"),
    ("iviti", "ive"),
    ("enci", "ence"),
    ("anci", "ance"),
    ("izer", "ize"),
    ("alli", "al"),
    ("ator", "ate"),
    ("logi", "log"),
    ("bli", "ble"),
    ("eli", "e"),
];
const SHORT_ENDINGS: [(&str, &str); 7] = [
    ("icate", "ic"),
    ("ative", ""),
    ("alize", "al"),
    ("iciti", "ic"),
    ("ical", "ic"),
    ("ness", ""),
    ("ful", ""),
];
const LAST_ENDINGS: [&str; 19] = [
    "ement", "ance", "ence", "able", "ible", "ment", "ant", "ent", "ion", "ism", "ate", "iti", "ous", "ive", "ize",
    "al", "er", "ic", "ou",
];

/// Words that end in an s and are no plural. `statuses` is the one of `status`.
const NO_PLURALS: [&str; 12] = [
    "alias", "atlas", "bias", "bonus", "campus", "canvas", "census", "focus", "lens", "radius", "status", "virus",
];

struct Word(Vec<u8>);

impl Word {
    fn is_consonant(&self, i: usize) -> bool {
        match self.0[i] {
            b'a' | b'e' | b'i' | b'o' | b'u' => false,
            b'y' => i == 0 || !self.is_consonant(i - 1),
            _ => true,
        }
    }

    fn has_vowel(&self, end: usize) -> bool {
        (0..end).any(|i| !self.is_consonant(i))
    }

    /// How often a consonant follows a vowel in the first `end` letters.
    fn measure(&self, end: usize) -> usize {
        (1..end)
            .filter(|i| self.is_consonant(*i) && !self.is_consonant(i - 1))
            .count()
    }

    /// Whether the first `end` letters end in the same consonant twice.
    fn ends_double(&self, end: usize) -> bool {
        end > 1 && self.0[end - 1] == self.0[end - 2] && self.is_consonant(end - 1)
    }

    /// Whether they end like `hop` or `fil`: a short syllable that had an `e`.
    fn ends_short(&self, end: usize) -> bool {
        end > 2
            && self.is_consonant(end - 3)
            && !self.is_consonant(end - 2)
            && self.is_consonant(end - 1)
            && !matches!(self.0[end - 1], b'w' | b'x' | b'y')
    }

    fn swap(&mut self, cut: usize, with: &str) {
        self.0.truncate(self.0.len() - cut);
        self.0.extend_from_slice(with.as_bytes());
    }

    fn plurals(&mut self) {
        if NO_PLURALS.iter().any(|word| self.0 == word.as_bytes()) {
            return;
        }
        if self.0.ends_with(b"sses") || self.0.ends_with(b"ies") {
            self.swap(2, "");
        } else if self.0.ends_with(b"s") && !self.0.ends_with(b"ss") {
            self.swap(1, "");
        }
    }

    fn past_and_progressive(&mut self) {
        let len = self.0.len();
        if self.0.ends_with(b"eed") {
            if self.measure(len - 3) > 0 {
                self.swap(1, "");
            }
            return;
        }
        let cut = match () {
            _ if self.0.ends_with(b"ed") && self.has_vowel(len - 2) => 2,
            _ if self.0.ends_with(b"ing") && self.has_vowel(len - 3) => 3,
            _ => return,
        };
        self.swap(cut, "");
        let len = self.0.len();
        let had_e = [&b"at"[..], b"bl", b"iz"].iter().any(|end| self.0.ends_with(end));
        if had_e {
            self.swap(0, "e");
        } else if self.ends_double(len) && !matches!(self.0[len - 1], b'l' | b's' | b'z') {
            self.swap(1, "");
        } else if self.measure(len) == 1 && self.ends_short(len) {
            self.swap(0, "e");
        }
    }

    /// Puts something in the place of the first of these endings that the word
    /// has, when the rest has more than `least` in [`Word::measure`].
    fn replace_first(&mut self, endings: &[(&str, &str)], least: usize) {
        if let Some((end, with)) = endings.iter().find(|(end, _)| self.0.ends_with(end.as_bytes())) {
            if self.measure(self.0.len() - end.len()) > least {
                self.swap(end.len(), with);
            }
        }
    }

    fn last_endings(&mut self) {
        let Some(end) = LAST_ENDINGS.iter().find(|end| self.0.ends_with(end.as_bytes())) else {
            return;
        };
        let rest = self.0.len() - end.len();
        // `ion` only behind an s or a t: `adoption`, not `opinion`.
        let fits = *end != "ion" || (rest > 0 && matches!(self.0[rest - 1], b's' | b't'));
        if fits && self.measure(rest) > 1 {
            self.swap(end.len(), "");
        }
    }

    fn silent_letters(&mut self) {
        if self.0.ends_with(b"e") {
            let rest = self.0.len() - 1;
            let measure = self.measure(rest);
            if measure > 1 || (measure == 1 && !self.ends_short(rest)) {
                self.swap(1, "");
            }
        }
        let len = self.0.len();
        if self.0.ends_with(b"ll") && self.measure(len - 1) > 1 {
            self.swap(1, "");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_forms_of_a_word_share_its_stem() {
        // From the paper, one for each rule.
        for (word, expected) in [
            ("caresses", "caress"),
            ("ponies", "poni"),
            ("cats", "cat"),
            ("feed", "feed"),
            ("agreed", "agre"),
            ("plastered", "plaster"),
            ("bled", "bled"),
            ("motoring", "motor"),
            ("sing", "sing"),
            ("conflated", "conflat"),
            ("troubled", "troubl"),
            ("sized", "size"),
            ("hopping", "hop"),
            ("falling", "fall"),
            ("hissing", "hiss"),
            ("failing", "fail"),
            ("filing", "file"),
            ("happy", "happi"),
            ("sky", "sky"),
            ("relational", "relat"),
            ("conditional", "condit"),
            ("digitizer", "digit"),
            ("radically", "radic"),
            ("vietnamization", "vietnam"),
            ("operator", "oper"),
            ("hopefulness", "hope"),
            ("sensibility", "sensibl"),
            ("triplicate", "triplic"),
            ("formative", "form"),
            ("electrical", "electr"),
            ("goodness", "good"),
            ("allowance", "allow"),
            ("adjustment", "adjust"),
            ("adoption", "adopt"),
            ("opinion", "opinion"),
            ("probate", "probat"),
            ("rate", "rate"),
            ("cease", "ceas"),
            ("controlling", "control"),
            ("roll", "roll"),
        ] {
            assert_eq!(stem(word), expected, "{word}");
        }
        for forms in [
            &["renew", "renews", "renewed", "renewing", "renewal"][..],
            &["retry", "retries", "retried"],
            &["index", "indexes", "indexed", "indexing", "indexer"],
            &["compress", "compressed", "compression", "compressing"],
            &["store", "stores", "stored", "storing"],
            &["focus", "focuses", "focused", "focusing"],
            &["menu", "menus"],
        ] {
            let stems: Vec<String> = forms.iter().map(|w| stem(w)).collect();
            assert!(stems.iter().all(|s| *s == stems[0]), "{forms:?}: {stems:?}");
        }
        for word in NO_PLURALS {
            assert_eq!(stem(&format!("{word}es")), stem(word), "{word}");
        }
    }

    #[test]
    fn what_is_no_english_word_stays() {
        for word in ["", "a", "id", "sha256", "straße", "x86", "日本語"] {
            assert_eq!(stem(word), word);
        }
        // Whatever comes in, a stem comes out.
        for word in ["sss", "eed", "ing", "yyy", "ies", "eee", "bbb", "ization", "ll"] {
            assert!(stem(word).len() <= word.len() + 1, "{word}");
        }
    }

    #[test]
    fn the_list_of_function_words_is_in_order() {
        assert!(MORE_FUNCTION_WORDS.windows(2).all(|w| w[0] < w[1]));
        assert!(is_function_word("the") && is_function_word("without") && !is_function_word("invoice"));
    }
}
