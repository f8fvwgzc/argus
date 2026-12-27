//! SQL text as a row of tokens.
//!
//! One pass, whatever the text is: what is opened and never closed (a quote, a
//! brace, a `$$`) is looked for once, and then every further one of its kind is
//! an ordinary sign.

use super::marks::{self, Way};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Kind {
    Word,
    /// A name in double quotes, backticks or square brackets.
    Name,
    /// A string literal.
    Text,
    /// `$$ ... $$`.
    Body,
    Number,
    /// What a program fills in: `${x}`, `{x}`, `%s`, `$x`, `:x`.
    Hole,
    Sign,
    /// `;`
    Semicolon,
    /// The end of a statement whatever is still open: `GO` or `/` on a line of
    /// its own, MySQL's DELIMITER.
    End,
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Token<'a> {
    pub kind: Kind,
    /// Without its quotes.
    pub text: &'a str,
    pub line: i64,
    /// Where it stands in the text, with its quotes.
    pub start: usize,
    pub end: usize,
    /// The first one on its line.
    pub first: bool,
    /// The string has `\'` and the like (`E'...'`, MySQL).
    pub escapes: bool,
}

impl Token<'_> {
    pub fn is(&self, word: &str) -> bool {
        self.kind == Kind::Word && self.text.eq_ignore_ascii_case(word)
    }

    pub fn is_any(&self, words: &[&str]) -> bool {
        words.iter().any(|w| self.is(w))
    }

    pub fn is_sign(&self, sign: &str) -> bool {
        self.kind == Kind::Sign && self.text == sign
    }

    /// The text of a string literal or a quoted name, without the doubling of
    /// its quotes.
    pub fn plain(&self, sql: &str) -> String {
        let quote = sql[self.start..self.end].chars().last().unwrap_or(' ');
        let mut out = String::with_capacity(self.text.len());
        let mut chars = self.text.chars().peekable();
        while let Some(c) = chars.next() {
            if c == '\\' && self.escapes {
                out.extend(chars.next().map(|e| match e {
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    other => other,
                }));
                continue;
            }
            out.push(c);
            if c == quote && matches!(self.kind, Kind::Text | Kind::Name) && chars.peek() == Some(&quote) {
                chars.next();
            }
        }
        out
    }
}

/// Where the text stands, which says what else than SQL can be in it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Place {
    /// A `.sql` file: commands of the shells (`\connect`, `.mode`, `PROMPT`).
    File,
    /// A string of a program: `\n` and `\"` may stand there as in the source.
    Program,
    /// The body of a block or the string of an `EXECUTE`.
    Block,
}

/// What was opened and has no end in the rest of the text.
#[derive(Debug, Clone, Default)]
struct Unclosed {
    text: bool,
    double: bool,
    back: bool,
    body: bool,
    brace: bool,
    oracle: bool,
    data: bool,
}

#[derive(Debug, Clone)]
pub(super) struct Lexer<'a> {
    sql: &'a str,
    place: Place,
    at: usize,
    line: i64,
    /// Nothing but space so far on this line.
    fresh: bool,
    /// MySQL: `\'` does not end a string.
    escapes: bool,
    liquibase: bool,
    /// MySQL's DELIMITER, when it is not `;`.
    delimiter: Option<&'a str>,
    unclosed: Unclosed,
    /// The token before is a word that a table name follows.
    before_table: bool,
    /// Nothing of a statement yet.
    begins: bool,
}

/// A `#` behind one of these starts the name of a temporary table of SQL
/// Server; elsewhere it starts a comment of MySQL.
const BEFORE_TABLE: &[&str] = &["TABLE", "EXISTS", "INTO", "FROM", "JOIN", "UPDATE", "ON"];

/// Lines of SQL*Plus that are text, not SQL.
const TEXT_LINES: &[&str] = &["PROMPT", "REM", "REMARK", "SPOOL", "WHENEVER"];

pub(super) fn contains_word(text: &str, word: &str) -> bool {
    text.as_bytes()
        .windows(word.len())
        .any(|w| w.eq_ignore_ascii_case(word.as_bytes()))
}

impl<'a> Lexer<'a> {
    pub fn new(sql: &'a str, line: i64, place: Place) -> Self {
        let mysql = || sql.contains('`') || contains_word(sql, "engine=") || contains_word(sql, "auto_increment");
        Lexer {
            sql,
            place,
            at: 0,
            line,
            fresh: true,
            escapes: sql.contains("\\'") && mysql(),
            liquibase: sql.contains("--") && contains_word(sql, "liquibase formatted sql"),
            delimiter: None,
            unclosed: Unclosed::default(),
            before_table: false,
            begins: true,
        }
    }

    fn byte(&self, ahead: usize) -> u8 {
        self.sql.as_bytes().get(self.at + ahead).copied().unwrap_or(0)
    }

    fn rest(&self) -> &'a str {
        &self.sql[self.at..]
    }

    /// The rest of the line, without its end.
    fn rest_of_line(&self) -> &'a str {
        let rest = self.rest();
        &rest[..rest.find('\n').unwrap_or(rest.len())]
    }

    fn token(&mut self, kind: Kind, start: usize, text: &'a str) -> Token<'a> {
        let token = Token {
            kind,
            text,
            line: self.line,
            start,
            end: self.at,
            first: self.fresh,
            escapes: false,
        };
        self.fresh = false;
        self.before_table = token.is_any(BEFORE_TABLE);
        self.begins = matches!(kind, Kind::Semicolon | Kind::End);
        token
    }

    /// A token of the next `len` bytes.
    fn take(&mut self, kind: Kind, len: usize) -> Token<'a> {
        let start = self.at;
        self.at += len;
        self.token(kind, start, &self.sql[start..start + len])
    }

    /// A token that ends at `end` and can hold line ends; `inner` is its text.
    fn take_lines(&mut self, kind: Kind, start: usize, inner: (usize, usize), end: usize) -> Token<'a> {
        self.at = end;
        let token = self.token(kind, start, &self.sql[inner.0..inner.1]);
        self.line += count_lines(&self.sql[start..end]);
        token
    }

    fn skip_line(&mut self) {
        self.at += self.rest_of_line().len();
    }

    /// The data behind `COPY ... FROM stdin;`, up to the line `\.`.
    pub fn skip_data(&mut self) {
        if self.unclosed.data {
            return;
        }
        let mut at = self.at;
        for (n, line) in self.rest().split_inclusive('\n').enumerate() {
            at += line.len();
            if line.trim_end() == "\\." {
                self.line += n as i64;
                self.line += i64::from(line.ends_with('\n'));
                self.at = at;
                self.fresh = true;
                return;
            }
        }
        self.unclosed.data = true;
    }

    /// Goes to the next comment that opens a way forward, or to the end.
    fn skip_way_back(&mut self) {
        for line in self.rest().split_inclusive('\n') {
            let note = line.trim_start();
            let way = note
                .starts_with(['-', '#'])
                .then(|| marks::way(note, self.liquibase))
                .flatten();
            if way == Some(Way::Forward) {
                return;
            }
            self.at += line.len();
            self.line += i64::from(line.ends_with('\n'));
            self.fresh = true;
        }
    }

    /// A comment up to the end of the line; gives a token when it ends the
    /// statement.
    fn comment(&mut self) -> Option<Token<'a>> {
        let note = self.rest_of_line();
        let way = self.fresh.then(|| marks::way(note, self.liquibase)).flatten();
        self.skip_line();
        if way == Some(Way::Back) {
            self.skip_way_back();
        }
        // Drizzle: `--> statement-breakpoint`.
        (way.is_some() || note.starts_with("-->")).then(|| self.take(Kind::End, 0))
    }

    fn block_comment(&mut self) {
        let rest = self.rest();
        let end = rest.get(2..).and_then(|r| r.find("*/")).map_or(rest.len(), |i| i + 4);
        self.line += count_lines(&rest[..end]);
        self.at += end;
    }

    /// A string literal whose quote stands at `open`; the token starts at `start`.
    fn string(&mut self, start: usize, open: usize, escapes: bool) -> Option<Token<'a>> {
        if self.unclosed.text {
            return None;
        }
        let bytes = self.sql.as_bytes();
        let mut i = open + 1;
        while i < bytes.len() {
            match bytes[i] {
                b'\\' if escapes => i += 2,
                b'\'' if bytes.get(i + 1) == Some(&b'\'') => i += 2,
                b'\'' => {
                    let mut token = self.take_lines(Kind::Text, start, (open + 1, i), i + 1);
                    token.escapes = escapes;
                    return Some(token);
                }
                _ => i += 1,
            }
        }
        self.unclosed.text = true;
        None
    }

    /// Oracle: `q'[it's]'`.
    fn q_string(&mut self, start: usize, quote: usize) -> Option<Token<'a>> {
        if self.unclosed.oracle {
            return None;
        }
        let inner = self.sql.get(quote + 1..)?;
        let open = inner.chars().next()?;
        let close = match open {
            '[' => ']',
            '(' => ')',
            '{' => '}',
            '<' => '>',
            c if c.is_alphanumeric() || c.is_whitespace() => return None,
            other => other,
        };
        let from = quote + 1 + open.len_utf8();
        let len = self.sql[from..].find(&format!("{close}'"));
        self.unclosed.oracle = len.is_none();
        let len = len?;
        Some(self.take_lines(Kind::Text, start, (from, from + len), from + len + close.len_utf8() + 1))
    }

    /// `"name"` or `` `name` ``.
    fn quoted(&mut self, quote: u8) -> Option<Token<'a>> {
        let gone = if quote == b'"' {
            self.unclosed.double
        } else {
            self.unclosed.back
        };
        if gone {
            return None;
        }
        let bytes = self.sql.as_bytes();
        let start = self.at;
        let mut i = start + 1;
        while i < bytes.len() {
            if bytes[i] != quote {
                i += 1;
            } else if bytes.get(i + 1) == Some(&quote) {
                i += 2;
            } else {
                // `\"name\"` as it stands in the source of a program.
                let end = if bytes[i - 1] == b'\\' && i > start + 1 {
                    i - 1
                } else {
                    i
                };
                return Some(self.take_lines(Kind::Name, start, (start + 1, end), i + 1));
            }
        }
        match quote {
            b'"' => self.unclosed.double = true,
            _ => self.unclosed.back = true,
        }
        None
    }

    /// `[name]` of SQL Server; not `int[3]`, `ARRAY[1]` or `a[i]`.
    fn bracket(&mut self) -> Option<Token<'a>> {
        let before = self.sql[..self.at].chars().next_back();
        if before.is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | ']' | ')' | '"')) {
            return None;
        }
        let start = self.at;
        let inner: usize = self
            .sql
            .get(start + 1..)?
            .chars()
            .take(129)
            .take_while(|c| c.is_alphanumeric() || matches!(c, '_' | ' ' | '-' | '#' | '$' | '.' | '@' | '/'))
            .map(char::len_utf8)
            .sum();
        let end = start + 1 + inner;
        let named = self.sql[start + 1..end].contains(|c: char| c.is_alphabetic() || c == '_');
        (named && self.sql.as_bytes().get(end) == Some(&b']'))
            .then(|| self.take_lines(Kind::Name, start, (start + 1, end), end + 1))
    }

    /// `${x}`, `{x}`, `{{ x }}`.
    fn brace(&mut self, start: usize, open: usize) -> Option<Token<'a>> {
        if self.unclosed.brace {
            return None;
        }
        let mut depth = 0usize;
        for (i, b) in self.sql.as_bytes()[open..].iter().enumerate() {
            match b {
                b'{' => depth += 1,
                b'}' => depth -= 1,
                _ => {}
            }
            if depth == 0 {
                let end = open + i + 1;
                return Some(self.take_lines(Kind::Hole, start, (start, end), end));
            }
        }
        self.unclosed.brace = true;
        None
    }

    fn dollar(&mut self) -> Token<'a> {
        let start = self.at;
        if self.byte(1) == b'{' {
            if let Some(hole) = self.brace(start, start + 1) {
                return hole;
            }
        }
        let name: usize = self.sql[start + 1..]
            .chars()
            .take_while(|c| c.is_alphanumeric() || *c == '_')
            .map(char::len_utf8)
            .sum();
        let digit = self.byte(1).is_ascii_digit();
        let from = start + 1 + name;
        if self.byte(1 + name) == b'$' && !digit && !self.unclosed.body {
            let tag = &self.sql[start..=from];
            if let Some(len) = self.sql[from + 1..].find(tag) {
                let inner = (from + 1, from + 1 + len);
                return self.take_lines(Kind::Body, start, inner, inner.1 + tag.len());
            }
            self.unclosed.body = true;
        }
        match name {
            0 => self.take(Kind::Sign, 1),
            _ => self.take(Kind::Hole, 1 + name),
        }
    }

    /// `%s`, `%I`, `%1$I`, `%(name)s`.
    fn percent(&self) -> Option<usize> {
        let rest = &self.rest().as_bytes()[1..];
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        let mut i = match rest.get(digits) {
            Some(b'$') if digits > 0 => digits + 1,
            _ => 0,
        };
        if rest.first() == Some(&b'(') {
            let word = rest[1..]
                .iter()
                .take(64)
                .take_while(|b| b.is_ascii_alphanumeric() || **b == b'_')
                .count();
            if rest.get(word + 1) != Some(&b')') {
                return None;
            }
            i = word + 2;
        }
        let letter = matches!(rest.get(i), Some(b's' | b'd' | b'I' | b'L' | b'v'));
        let ends = !rest.get(i + 1).is_some_and(|b| b.is_ascii_alphanumeric());
        (letter && ends).then_some(i + 2)
    }

    fn word(&mut self) -> Token<'a> {
        let in_program = self.place == Place::Program;
        let mut len = 0;
        let mut chars = self.rest().chars().peekable();
        while let Some(c) = chars.next() {
            let goes_on = c.is_alphanumeric()
                || c == '_'
                || (c == '#' && len == 0)
                || (c == '#' && self.before_table)
                // `v$session` of Oracle; in a program `orders_$year`.
                || (c == '$' && len > 0 && !in_program && chars.peek() != Some(&'{'));
            if !goes_on {
                break;
            }
            len += c.len_utf8();
        }
        let text = &self.rest()[..len];
        let quote = self.at + len;
        if self.byte(len) == b'\'' && len <= 2 {
            let start = self.at;
            let string = match text {
                "q" | "Q" | "nq" | "NQ" | "Nq" => self.q_string(start, quote),
                "e" | "E" => self.string(start, quote, true),
                "n" | "N" | "b" | "B" | "x" | "X" | "r" | "R" => self.string(start, quote, self.escapes),
                _ => None,
            };
            if let Some(string) = string {
                return string;
            }
        }
        self.take(Kind::Word, len)
    }

    /// A line that is a command: what it ends, or `None` when it is none.
    fn command(&mut self) -> Option<Option<Token<'a>>> {
        let line = self.rest_of_line();
        let word = line.split_whitespace().next().unwrap_or("");
        let after = line[word.len()..].trim();
        if word.eq_ignore_ascii_case("GO")
            && (after.trim_end_matches(';').is_empty() || after.bytes().all(|b| b.is_ascii_digit()))
            || word == "/" && after.is_empty()
        {
            let end = self.take(Kind::End, word.len());
            self.skip_line();
            return Some(Some(end));
        }
        if word.eq_ignore_ascii_case("DELIMITER") && !after.is_empty() {
            let delimiter = after.split_whitespace().next().unwrap_or(";");
            if delimiter.bytes().all(|b| b"$/;|@^\\!%&~*".contains(&b)) {
                self.skip_line();
                self.delimiter = (delimiter != ";").then_some(delimiter);
                return Some(Some(self.take(Kind::End, 0)));
            }
        }
        if self.place != Place::File || !self.begins {
            return None;
        }
        // `.mode` of SQLite, `:setvar` of SQL Server.
        let other_shell =
            matches!(self.byte(0), b'.' | b':' | b'!' | b'@') && self.byte(1).is_ascii_alphabetic() && after != ";";
        if other_shell || TEXT_LINES.iter().any(|w| word.eq_ignore_ascii_case(w)) {
            self.skip_line();
            return Some(None);
        }
        None
    }

    /// What starts with a sign, or `None` when it is skipped.
    fn sign(&mut self, b: u8) -> Option<Token<'a>> {
        let next = self.byte(1);
        match b {
            b'\'' => {
                if let Some(token) = self.string(self.at, self.at, self.escapes) {
                    return Some(token);
                }
            }
            b'"' | b'`' => {
                if let Some(token) = self.quoted(b) {
                    return Some(token);
                }
            }
            b'[' => {
                if let Some(token) = self.bracket() {
                    return Some(token);
                }
            }
            b'{' => {
                if let Some(token) = self.brace(self.at, self.at) {
                    return Some(token);
                }
            }
            b'$' => return Some(self.dollar()),
            // `#{table}` of Ruby.
            b'#' if next == b'{' => {
                if let Some(token) = self.brace(self.at, self.at + 1) {
                    return Some(token);
                }
            }
            b'%' => {
                if let Some(len) = self.percent() {
                    return Some(self.take(Kind::Hole, len));
                }
            }
            b':' if next == b':' => return Some(self.take(Kind::Sign, 2)),
            b':' if next.is_ascii_alphabetic() => {
                let before = self.sql[..self.at].chars().next_back();
                if !before.is_some_and(|c| c.is_alphanumeric() || matches!(c, '_' | ':' | ']' | ')')) {
                    let name = self.rest()[1..]
                        .bytes()
                        .take_while(|b| b.is_ascii_alphanumeric() || *b == b'_')
                        .count();
                    return Some(self.take(Kind::Hole, 1 + name));
                }
            }
            b';' if self.delimiter.is_none() => return Some(self.take(Kind::Semicolon, 1)),
            // `\connect` ends at its line; `\gexec` runs what stands before it.
            b'\\' if self.place == Place::File => {
                self.skip_line();
                return Some(self.take(Kind::End, 0));
            }
            b'\\' => {
                self.at += if matches!(next, b'n' | b't' | b'r') { 2 } else { 1 };
                return None;
            }
            _ => {}
        }
        Some(self.take(Kind::Sign, 1))
    }
}

impl<'a> Iterator for Lexer<'a> {
    type Item = Token<'a>;

    fn next(&mut self) -> Option<Token<'a>> {
        loop {
            let c = self.rest().chars().next()?;
            let (b, next) = (self.byte(0), self.byte(1));
            if c == '\n' {
                self.at += 1;
                self.line += 1;
                self.fresh = true;
                continue;
            }
            if c.is_whitespace() || c == '\u{feff}' {
                self.at += c.len_utf8();
                continue;
            }
            // A comment is no command, and one line can hold thousands of them.
            if self.fresh && !(b == b'/' && next == b'*') {
                match self.command() {
                    Some(Some(token)) => return Some(token),
                    Some(None) => continue,
                    None => {}
                }
            }
            if let Some(delimiter) = self.delimiter {
                if self.rest().starts_with(delimiter) {
                    return Some(self.take(Kind::End, delimiter.len()));
                }
            }
            let temporary = b == b'#' && self.before_table && (next.is_ascii_alphabetic() || next == b'#');
            if c.is_alphabetic() || c == '_' || temporary {
                return Some(self.word());
            }
            // `data #> '{a}'` is an operator, `# text` a comment.
            let hash = b == b'#' && !matches!(next, b'>' | b'-' | b'{') && {
                let before = self.sql[..self.at].chars().next_back();
                before.is_none_or(|c| c.is_whitespace() || matches!(c, ',' | ';' | '('))
            };
            if b == b'-' && next == b'-' || hash {
                match self.comment() {
                    Some(end) => return Some(end),
                    None => continue,
                }
            }
            if b == b'/' && next == b'*' {
                self.block_comment();
                continue;
            }
            if b.is_ascii_digit() || b == b'.' && next.is_ascii_digit() {
                let rest = self.rest().as_bytes();
                let mut len = 1;
                while rest.get(len).is_some_and(|b| {
                    b.is_ascii_alphanumeric()
                        || matches!(b, b'.' | b'_')
                        || matches!(b, b'-' | b'+') && matches!(rest[len - 1], b'e' | b'E')
                }) {
                    len += 1;
                }
                return Some(self.take(Kind::Number, len));
            }
            if b >= 0x80 {
                return Some(self.take(Kind::Sign, c.len_utf8()));
            }
            if let Some(token) = self.sign(b) {
                return Some(token);
            }
        }
    }
}

pub(super) fn count_lines(text: &str) -> i64 {
    text.bytes().filter(|b| *b == b'\n').count() as i64
}
