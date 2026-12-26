//! Where a piece of TypeScript ends that stands in markup.
//!
//! Text, templates, comments and regular expressions can hold brackets that close
//! nothing, so they are passed over. The rest is only looked at for its brackets and for
//! the few words and signs that say how markup is read around it.

use std::ops::Range;

/// What the caller has to look at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Seen {
    /// The bracket that closes what the code stands in.
    End(usize),
    /// The range is over, and everything that was opened in it is closed.
    Over,
    /// `<` where a value starts: in Astro that is a tag.
    Tag(usize),
}

/// A word or a sign that stands in no bracket of the code.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Mark {
    pub at: usize,
    pub what: What,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum What {
    /// `as`, `then`, `catch`: what `{#each}` and `{#await}` of Svelte are made of.
    As,
    Then,
    Catch,
    /// `(`
    Opens,
    /// `;`
    Semicolon,
}

pub(super) struct Code<'s> {
    src: &'s [u8],
    pub at: usize,
    end: usize,
    /// What closes each bracket that is open; a back quote for a template.
    open: Vec<u8>,
    /// A value can start here: `/` starts a regular expression, and `<` a tag.
    is_value: bool,
    /// Only what is opened at the start is read.
    is_one: bool,
    pub marks: Vec<Mark>,
}

/// Words behind which a value starts.
const BEFORE_VALUES: &[&[u8]] = &[
    b"await",
    b"case",
    b"delete",
    b"do",
    b"else",
    b"in",
    b"instanceof",
    b"new",
    b"of",
    b"return",
    b"throw",
    b"typeof",
    b"void",
    b"yield",
];

/// Whether a name can have this byte in it.
pub(crate) fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || b == b'$' || b >= 0x80
}

impl<'s> Code<'s> {
    pub fn new(src: &'s [u8], range: Range<usize>) -> Code<'s> {
        Code {
            src,
            at: range.start,
            end: range.end,
            open: Vec::new(),
            is_value: true,
            is_one: false,
            marks: Vec::new(),
        }
    }

    /// Goes behind the template whose back quote stands here.
    pub fn behind_template(&mut self) -> Option<()> {
        self.enter(b'`');
        self.is_one = true;
        loop {
            match self.next()? {
                Seen::Over => return Some(()),
                Seen::Tag(_) => self.pass(),
                Seen::End(_) => return None,
            }
        }
    }

    /// Goes on behind something that the caller has read, which was a value.
    pub fn go_on(&mut self, at: usize) {
        self.at = at;
        self.is_value = false;
    }

    /// Reads up to the next thing that the caller decides on. `None` when a bracket, a
    /// text or a comment is not closed, or a bracket closes another one.
    pub fn next(&mut self) -> Option<Seen> {
        while self.at < self.end && !(self.is_one && self.open.is_empty()) {
            if self.open.last() == Some(&b'`') {
                self.template();
                continue;
            }
            let b = self.src[self.at];
            match b {
                b'\'' | b'"' => {
                    self.at = self.behind_text(b)?;
                    self.is_value = false;
                }
                b'`' => self.enter(b'`'),
                b'/' if self.is_next(b'/') => {
                    let line = &self.src[self.at..self.end];
                    // It would take what closes the code with it.
                    self.at += line.iter().position(|b| *b == b'\n')?;
                }
                b'/' if self.is_next(b'*') => self.at = find(self.src, b"*/", self.at + 2..self.end)? + 2,
                b'/' if self.is_value => match self.behind_pattern() {
                    Some(at) => self.go_on(at),
                    None => self.at += 1,
                },
                b'(' => {
                    self.mark(What::Opens);
                    self.enter(b')');
                }
                b'[' => self.enter(b']'),
                b'{' => self.enter(b'}'),
                b')' | b']' | b'}' => match self.open.pop() {
                    None => return Some(Seen::End(self.at)),
                    Some(closer) if closer == b => self.go_on(self.at + 1),
                    Some(_) => return None,
                },
                b'<' if self.is_value => return Some(Seen::Tag(self.at)),
                b' ' | b'\t' | b'\n' | b'\r' => self.at += 1,
                _ if is_word(b) => self.word(),
                _ => {
                    if b == b';' {
                        self.mark(What::Semicolon);
                    }
                    self.at += 1;
                    self.is_value = b != b'.';
                }
            }
        }
        self.open.is_empty().then_some(Seen::Over)
    }

    /// `<` is a sign here, and starts no tag.
    pub fn pass(&mut self) {
        self.at += 1;
    }

    fn is_next(&self, b: u8) -> bool {
        self.at + 1 < self.end && self.src[self.at + 1] == b
    }

    fn enter(&mut self, closer: u8) {
        self.open.push(closer);
        self.at += 1;
        self.is_value = true;
    }

    fn mark(&mut self, what: What) {
        if self.open.is_empty() {
            self.marks.push(Mark { at: self.at, what });
        }
    }

    /// One step in the text of a template.
    fn template(&mut self) {
        match self.src[self.at] {
            b'\\' => self.at += 2,
            b'`' => {
                self.open.pop();
                self.go_on(self.at + 1);
            }
            b'$' if self.is_next(b'{') => {
                self.at += 1;
                self.enter(b'}');
            }
            _ => self.at += 1,
        }
    }

    fn word(&mut self) {
        let start = self.at;
        while self.at < self.end && is_word(self.src[self.at]) {
            self.at += 1;
        }
        let word = &self.src[start..self.at];
        let what = match word {
            b"as" => Some(What::As),
            b"then" => Some(What::Then),
            b"catch" => Some(What::Catch),
            _ => None,
        };
        // `promise.then` is none.
        let is_part = start > 0 && self.src[start - 1] == b'.';
        if let Some(what) = what.filter(|_| self.open.is_empty() && !is_part) {
            self.marks.push(Mark { at: start, what });
        }
        self.is_value = BEFORE_VALUES.contains(&word) && !is_part;
    }

    /// Behind the text that starts here. It stands on one line.
    fn behind_text(&self, quote: u8) -> Option<usize> {
        let mut at = self.at + 1;
        while at < self.end {
            match self.src[at] {
                b'\\' => at += 2,
                b'\n' => return None,
                b if b == quote => return Some(at + 1),
                _ => at += 1,
            }
        }
        None
    }

    /// Behind the regular expression that starts here, when the line has one.
    fn behind_pattern(&self) -> Option<usize> {
        let (mut at, mut in_class) = (self.at + 1, false);
        while at < self.end {
            match self.src[at] {
                b'\\' => at += 1,
                b'\n' => return None,
                b'[' => in_class = true,
                b']' => in_class = false,
                b'/' if !in_class => {
                    let flags = self.src[at + 1..self.end].iter();
                    return Some(at + 1 + flags.take_while(|b| b.is_ascii_alphabetic()).count());
                }
                _ => {}
            }
            at += 1;
        }
        None
    }
}

/// The marks of a piece of code that is whole: nothing in it is left open, and it closes
/// nothing that is opened before it.
pub(super) fn marks_of(src: &[u8], range: Range<usize>) -> Option<Vec<Mark>> {
    let mut code = Code::new(src, range);
    loop {
        match code.next()? {
            Seen::Over => return Some(code.marks),
            Seen::Tag(_) => code.pass(),
            Seen::End(_) => return None,
        }
    }
}

/// The brace that closes the code starting at `at`.
pub(super) fn closing_brace(src: &[u8], at: usize, end: usize) -> Option<usize> {
    let mut code = Code::new(src, at..end);
    loop {
        match code.next()? {
            Seen::End(at) if src[at] == b'}' => return Some(at),
            Seen::Tag(_) => code.pass(),
            Seen::End(_) | Seen::Over => return None,
        }
    }
}

/// Where `what` stands first in a part of the text.
pub(super) fn find(src: &[u8], what: &[u8], range: Range<usize>) -> Option<usize> {
    let part = src.get(range.clone())?;
    let first = *what.first()?;
    let mut from = 0;
    while let Some(i) = part[from..].iter().position(|b| *b == first) {
        let at = from + i;
        if part[at..].starts_with(what) {
            return Some(range.start + at);
        }
        from = at + 1;
    }
    None
}

/// The range without the blanks around it.
pub(super) fn trimmed(src: &[u8], range: Range<usize>) -> Range<usize> {
    let part = &src[range.clone()];
    let before = part.iter().take_while(|b| b.is_ascii_whitespace()).count();
    let behind = part[before..]
        .iter()
        .rev()
        .take_while(|b| b.is_ascii_whitespace())
        .count();
    range.start + before..range.end - behind
}

#[cfg(test)]
mod tests {
    use super::*;

    fn closes_at(written: &str) -> Option<&str> {
        let end = closing_brace(written.as_bytes(), 0, written.len())?;
        Some(&written[..end])
    }

    #[test]
    fn a_brace_in_a_text_a_template_a_comment_or_a_pattern_closes_nothing() {
        for (written, code) in [
            ("a} b", "a"),
            ("a.b({ c: 1 })} b", "a.b({ c: 1 })"),
            ("'}' + \"}\"} b", "'}' + \"}\""),
            ("`}${a({ b })}}`} b", "`}${a({ b })}}`"),
            ("a /* } */} b", "a /* } */"),
            ("a // }\n} b", "a // }\n"),
            ("/[}/]}/.test(a)} b", "/[}/]}/.test(a)"),
            ("a / b / c} b", "a / b / c"),
            ("a < b} b", "a < b"),
            ("'it\\'s }'} b", "'it\\'s }'"),
        ] {
            assert_eq!(closes_at(written), Some(code), "{written}");
        }
    }

    #[test]
    fn what_is_not_closed_has_no_end() {
        for written in ["a", "a(}", "'a }", "`a }", "/* }", "a // }", "a]}", "{a}"] {
            assert_eq!(closes_at(written), None, "{written}");
        }
    }

    #[test]
    fn words_and_signs_count_outside_of_brackets() {
        let of = |written: &str| -> Option<Vec<(usize, What)>> {
            let marks = marks_of(written.as_bytes(), 0..written.len())?;
            Some(marks.into_iter().map(|m| (m.at, m.what)).collect())
        };
        assert_eq!(
            of("notes as note (note.id)"),
            Some(vec![(6, What::As), (14, What::Opens)])
        );
        assert_eq!(of("(a as b)"), Some(vec![(0, What::Opens)]));
        assert_eq!(of("a.then; b"), Some(vec![(6, What::Semicolon)]));
        assert_eq!(of("load() then x"), Some(vec![(4, What::Opens), (7, What::Then)]));
        assert_eq!(of("'a; as'"), Some(vec![]));
        assert_eq!(of("a) b"), None);
    }
}
