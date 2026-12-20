//! A source file as the names and marks it is made of, without its comments
//! and without what stands in its strings. That is as much as it takes to see
//! what is declared inside which braces; it is not a parser.

use super::words::is_word_byte;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Lang {
    Rust,
    Python,
    /// TypeScript and JavaScript.
    Script,
    Go,
    Java,
    Ruby,
    /// Others with braces, known only roughly.
    Braces,
}

/// The language a file is written in, if types can be found in it.
pub(super) fn language(path: &str) -> Option<Lang> {
    Some(match path.rsplit_once('.')?.1 {
        "rs" => Lang::Rust,
        "py" | "pyi" => Lang::Python,
        "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" => Lang::Script,
        "go" => Lang::Go,
        "java" => Lang::Java,
        "rb" => Lang::Ruby,
        "kt" | "kts" | "scala" | "swift" | "c" | "cc" | "cpp" | "cxx" | "h" | "hh" | "hpp" | "cs" | "php" | "dart"
        | "vue" | "svelte" | "astro" => Lang::Braces,
        _ => return None,
    })
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Token<'t> {
    /// A name, a mark, or the quote a string opens with.
    pub text: &'t str,
    pub at: usize,
    /// The first one of its line, and how far it is from the edge.
    pub first: bool,
    pub indent: usize,
}

pub(super) struct Source<'t> {
    pub raw: &'t str,
    pub lang: Lang,
    pub tokens: Vec<Token<'t>>,
    /// For each bracket the other one of its pair; the end for one without.
    pairs: Vec<usize>,
    /// For each token the bracket it stands in; the end when it is in none.
    around: Vec<usize>,
    /// Every bracket has its pair: the text was understood.
    pub whole: bool,
}

const MARKS: [&str; 9] = ["::", "->", "=>", "==", "!=", "<=", ">=", "&&", "||"];

impl<'t> Source<'t> {
    pub(super) fn new(raw: &'t str, lang: Lang) -> Source<'t> {
        let tokens = tokens(raw, lang);
        let mut pairs = vec![tokens.len(); tokens.len()];
        let (mut open, mut whole) = (Vec::new(), true);
        let mut around = Vec::with_capacity(tokens.len());
        for (i, token) in tokens.iter().enumerate() {
            around.push(open.last().copied().unwrap_or(tokens.len()));
            let opened_by = match token.text {
                "(" | "[" | "{" => {
                    open.push(i);
                    continue;
                }
                ")" => "(",
                "]" => "[",
                "}" => "{",
                _ => continue,
            };
            match open.pop() {
                Some(from) if tokens[from].text == opened_by => {
                    pairs[from] = i;
                    pairs[i] = from;
                }
                _ => whole = false,
            }
        }
        Source {
            raw,
            lang,
            whole: whole && open.is_empty(),
            tokens,
            pairs,
            around,
        }
    }

    pub(super) fn text(&self, i: usize) -> &'t str {
        self.tokens.get(i).map_or("", |t| t.text)
    }

    /// The text before `i`; "" at the start.
    pub(super) fn before(&self, i: usize) -> &'t str {
        i.checked_sub(1).map_or("", |i| self.text(i))
    }

    pub(super) fn is(&self, i: usize, text: &str) -> bool {
        self.text(i) == text
    }

    pub(super) fn first(&self, i: usize) -> bool {
        self.tokens.get(i).is_some_and(|t| t.first)
    }

    /// The name at `i`.
    pub(super) fn word(&self, i: usize) -> Option<&'t str> {
        Some(self.text(i)).filter(|t| t.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_'))
    }

    /// The other bracket of the pair at `i`.
    pub(super) fn pair(&self, i: usize) -> usize {
        self.pairs[i]
    }

    /// The opening bracket that `i` stands in.
    pub(super) fn around(&self, i: usize) -> Option<usize> {
        self.around.get(i).copied().filter(|open| *open < self.tokens.len())
    }

    /// The place after the group in brackets that opens at `i`.
    pub(super) fn after(&self, i: usize) -> usize {
        (self.pairs[i] + 1).min(self.tokens.len())
    }

    /// The place after `<…>` at `i`, when it holds only what types are made of.
    pub(super) fn after_angles(&self, i: usize) -> Option<usize> {
        let (mut depth, mut i) = (0usize, i);
        loop {
            match self.text(i) {
                "<" => depth += 1,
                ">" => depth -= 1,
                // `Map<A, Vec<B>>=` is nowhere; `a >= b` is no type.
                "" | ";" | "&&" | "||" | "==" | ">=" | "<=" | ")" | "]" | "}" => return None,
                "(" | "[" | "{" => {
                    i = self.after(i);
                    continue;
                }
                _ => {}
            }
            i += 1;
            if depth == 0 {
                return Some(i);
            }
        }
    }

    /// The names of `a::b.C` at `i`, and the place after them.
    pub(super) fn path(&self, i: usize) -> (Vec<&'t str>, usize) {
        let (mut names, mut i) = (Vec::new(), i);
        while let Some(name) = self.word(i) {
            names.push(name);
            i += 1;
            if !matches!(self.text(i), "::" | ".") || self.word(i + 1).is_none() {
                break;
            }
            i += 1;
        }
        (names, i)
    }

    /// The string that begins at `i`, or "".
    pub(super) fn string(&self, i: usize) -> &'t str {
        let Some(token) = self.tokens.get(i).filter(|t| is_quote(t.text)) else {
            return "";
        };
        let inside = &self.raw[token.at + 1..];
        &inside[..inside.find(token.text).unwrap_or(0)]
    }

    /// The text from the token `from` to the token `to`.
    pub(super) fn span(&self, from: usize, to: usize) -> &'t str {
        let at = |i: usize| self.tokens.get(i).map_or(self.raw.len(), |t| t.at);
        &self.raw[at(from)..at(to).max(at(from))]
    }
}

fn is_quote(text: &str) -> bool {
    matches!(text, "\"" | "'" | "`")
}

fn tokens(raw: &str, lang: Lang) -> Vec<Token<'_>> {
    let b = raw.as_bytes();
    let mut out: Vec<Token> = Vec::new();
    let (mut i, mut line, mut first) = (0, 0, true);
    while i < b.len() {
        let c = b[i];
        if c == b'\n' {
            (i, line, first) = (i + 1, i + 1, true);
            continue;
        }
        if c.is_ascii_whitespace() || !c.is_ascii() {
            i += 1;
            continue;
        }
        let before = out.last().map_or("", |t| t.text);
        let comment = comment_end(b, i, lang);
        let string = comment.is_none().then(|| string_end(b, i, lang, before)).flatten();
        let mut end = i + 1;
        if is_word_byte(c) {
            end = i + b[i..].iter().position(|b| !is_word_byte(*b)).unwrap_or(b.len() - i);
        } else if MARKS.iter().any(|m| b[i..].starts_with(m.as_bytes())) {
            end = i + 2;
        }
        if comment.is_none() {
            // Of a raw string (`r#"…"#`) the token is only the quote.
            let at = match string {
                Some(_) => i + b[i..].iter().position(|b| is_quote_byte(*b)).unwrap_or(0),
                None => i,
            };
            let text = &raw[at..if string.is_some() { at + 1 } else { end }];
            out.push(Token {
                text,
                at,
                first,
                indent: i - line,
            });
            first = false;
        }
        let next = comment.or(string).unwrap_or(end);
        if let Some(newline) = b[i..next].iter().rposition(|b| *b == b'\n') {
            (line, first) = (i + newline + 1, true);
        }
        i = next;
    }
    out
}

fn is_quote_byte(b: u8) -> bool {
    matches!(b, b'"' | b'\'' | b'`' | b'/')
}

/// Where the comment at `i` ends, if there is one.
fn comment_end(b: &[u8], i: usize, lang: Lang) -> Option<usize> {
    let rest = &b[i..];
    let line_end = || i + rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len());
    if matches!(lang, Lang::Python | Lang::Ruby) {
        return (rest[0] == b'#').then(line_end);
    }
    if rest.starts_with(b"//") {
        return Some(line_end());
    }
    if !rest.starts_with(b"/*") {
        return None;
    }
    let (mut depth, mut at) = (1, i + 2);
    while depth > 0 && at < b.len() {
        match &b[at..] {
            [b'*', b'/', ..] => (depth, at) = (depth - 1, at + 2),
            [b'/', b'*', ..] if lang == Lang::Rust => (depth, at) = (depth + 1, at + 2),
            _ => at += 1,
        }
    }
    Some(at)
}

/// Where the string at `i` ends, if there is one; also that of a regular
/// expression in a script. `before` is the last token.
fn string_end(b: &[u8], i: usize, lang: Lang, before: &str) -> Option<usize> {
    let rest = &b[i..];
    let until = |mark: &[u8], from: usize| {
        let found = b[from..].windows(mark.len()).position(|w| w == mark);
        found.map_or(b.len(), |at| from + at + mark.len())
    };
    match (rest[0], lang) {
        (b'r' | b'b' | b'c', Lang::Rust) => {
            // `r"…"`, `br#"…"#`; not `r#type`, and not the end of another name.
            let raw = rest.strip_prefix(b"b").or(rest.strip_prefix(b"c")).unwrap_or(rest);
            let raw = raw.strip_prefix(b"r")?;
            let hashes = raw.iter().take_while(|b| **b == b'#').count();
            let from = i + (rest.len() - raw.len()) + hashes + 1;
            (raw.get(hashes) == Some(&b'"')).then(|| until(&[b"\"", vec![b'#'; hashes].as_slice()].concat(), from))
        }
        (b'\'', Lang::Rust) => {
            // A character, not a lifetime.
            let letter = std::str::from_utf8(&rest[1..rest.len().min(5)]);
            let width = match letter {
                Ok(text) => text.chars().next()?.len_utf8(),
                // The bytes end inside a later character.
                Err(e) if e.valid_up_to() > 0 => {
                    rest[1..].iter().skip(1).take_while(|b| **b & 0xc0 == 0x80).count() + 1
                }
                Err(_) => return None,
            };
            if rest.get(1) == Some(&b'\\') {
                return Some(quoted_end(b, i, false));
            }
            (rest.get(1 + width) == Some(&b'\'')).then_some(i + width + 2)
        }
        (b'"', Lang::Python | Lang::Java | Lang::Braces) if rest.starts_with(b"\"\"\"") => {
            Some(until(b"\"\"\"", i + 3))
        }
        (b'\'', Lang::Python) if rest.starts_with(b"'''") => Some(until(b"'''", i + 3)),
        (b'"', _) => Some(quoted_end(b, i, matches!(lang, Lang::Rust | Lang::Ruby))),
        (b'\'', _) => Some(quoted_end(b, i, lang == Lang::Ruby)),
        (b'`', Lang::Go) => Some(until(b"`", i + 1)),
        (b'`', Lang::Script) => Some(template_end(b, i)),
        (b'/', Lang::Script) => {
            let value = "( , = : [ ! && || ? { } ; => return yield await case typeof";
            if !before.is_empty() && !value.split(' ').any(|v| v == before) {
                return None;
            }
            let (mut class, mut at) = (false, i + 1);
            loop {
                match b.get(at)? {
                    b'\n' => return None,
                    b'\\' => at += 1,
                    b'[' => class = true,
                    b']' => class = false,
                    b'/' if !class => return Some(at + 1),
                    _ => {}
                }
                at += 1;
            }
        }
        _ => None,
    }
}

/// The end of a string that begins at `i`: its quote, or the end of the line
/// when it must end there.
fn quoted_end(b: &[u8], i: usize, over_lines: bool) -> usize {
    let mut at = i + 1;
    while at < b.len() {
        match b[at] {
            b'\\' => at += 1,
            c if c == b[i] => return at + 1,
            b'\n' if !over_lines => return at,
            _ => {}
        }
        at += 1;
    }
    b.len()
}

/// The end of a template at `i`, past the code and the templates in it.
fn template_end(b: &[u8], i: usize) -> usize {
    // For each template that is open, how many braces of its code are.
    let (mut open, mut at) = (vec![0usize], i + 1);
    while at < b.len() {
        let Some(braces) = open.last_mut() else { return at };
        match (&b[at..], *braces) {
            ([b'\\', ..], _) => at += 1,
            ([b'`', ..], 0) => {
                open.pop();
            }
            ([b'`', ..], _) => open.push(0),
            ([b'$', b'{', ..], 0) => (*braces, at) = (1, at + 1),
            ([b'{', ..], n) if n > 0 => *braces += 1,
            ([b'}', ..], n) if n > 0 => *braces -= 1,
            ([b'"' | b'\'', ..], n) if n > 0 => at = quoted_end(b, at, false).max(at + 1) - 1,
            _ => {}
        }
        at += 1;
    }
    at.min(b.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(raw: &str, lang: Lang) -> String {
        let source = Source::new(raw, lang);
        assert!(source.whole, "{raw}");
        source.tokens.iter().map(|t| t.text).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn comments_and_strings_hide_their_braces() {
        for (lang, raw, seen) in [
            (
                Lang::Rust,
                "a /* { /* } */ { */ 'x' '{' '\\'' '\u{e9}' &'a r#\"\"{\"#.b \"\\\"{\n\" r#type // {\nc",
                "a ' ' ' ' & ' a \" . b \" r # type c",
            ),
            (Lang::Python, "a = '''{'''  # {\nb = '{\nc // d", "a = ' b = ' c / / d"),
            (
                Lang::Script,
                "a = `{${b ? `}` : '}'}{`; b = /[/{]\\/{/.c(d / e / f) // {",
                "a = ` ; b = / . c ( d / e / f )",
            ),
            (Lang::Go, "a := `{\\`; b := '{'", "a : = ` ; b : = '"),
            (Lang::Java, "a = \"\"\"\n{ \" {\"\"\"; b->c", "a = \" ; b -> c"),
        ] {
            assert_eq!(texts(raw, lang), seen, "{raw}");
        }
        assert!(!Source::new("a { (", Lang::Rust).whole);
        assert!(!Source::new("( }", Lang::Rust).whole);
        // Cut off anywhere, it ends.
        let all = "a '\\ \"\\ `${ `{` /* r##\"\u{e9} '''";
        for lang in [Lang::Rust, Lang::Python, Lang::Script, Lang::Go, Lang::Ruby] {
            for end in (0..all.len()).filter(|i| all.is_char_boundary(*i)) {
                Source::new(&all[..end], lang);
            }
        }
    }

    #[test]
    fn brackets_lines_and_strings_are_known() {
        let source = Source::new("f<A, B<C>>(x)\n  g = \"./h\"", Lang::Script);
        assert_eq!(
            (source.after_angles(1), source.pair(9), source.after(9)),
            (Some(9), 11, 12)
        );
        assert!(source.first(12) && source.tokens[12].indent == 2 && !source.first(13));
        assert_eq!((source.string(14), source.string(13)), ("./h", ""));
        assert_eq!(Source::new("a < b; c > d", Lang::Script).after_angles(1), None);
    }
}
