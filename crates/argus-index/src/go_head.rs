//! The head of a Go file as `go` reads it before it looks at the name of the file:
//! the package line and the imports (`readGoInfo` of the module index of `cmd/go`,
//! then `go/parser` on what that read). The index records what it cannot read or
//! parse there before it looks at the name or the build constraint of the file, so
//! `go` refuses the package on every system for it. Also the `#cgo` lines in front
//! of `import "C"` (`saveCgo`), and whether the file embeds files.

/// What `go` makes of the head of a file, or of its `#cgo` lines on one system.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    Fine,
    /// `go` refuses the package for it.
    Refused,
    /// Not known here: a character beyond ASCII where `go` takes only a letter or a
    /// digit, an escape in an import path, a folder that `${SRCDIR}` names, or a
    /// flag that `go` may not allow.
    Unknown,
}

/// The head of a Go file.
#[derive(Debug)]
pub(crate) struct Head {
    pub verdict: Verdict,
    /// The lines of the comment in front of each `import "C"`, as `go` reads them.
    pub cgo_lines: Vec<String>,
    /// True when the file imports `embed` and has a `//go:embed` comment.
    pub embeds: bool,
}

/// Reads the head of a Go file.
pub(crate) fn read(src: &[u8]) -> Head {
    let start = if src.starts_with(b"\xef\xbb\xbf") { 3 } else { 0 };
    let refused = Head {
        verdict: Verdict::Refused,
        cgo_lines: Vec::new(),
        embeds: false,
    };
    // A file that the reader cannot follow is no Go that compiles: `go` parses it
    // whole then, and this does not.
    let Ok(end) = head_end(src, start) else {
        return refused;
    };
    let Ok(text) = std::str::from_utf8(&src[start..end]) else {
        return refused;
    };
    let mut parser = Parser {
        scanner: Scanner {
            text,
            at: text.strip_prefix('\u{feff}').map_or(0, |_| 3),
            line: 1,
            insert_semi: false,
            semi_at: None,
            verdict: Verdict::Fine,
        },
        token: Token::default(),
        lead: None,
        verdict: Verdict::Fine,
        cgo_lines: Vec::new(),
        embed: false,
    };
    let parsed = parser.file();
    // What `go` surely refuses stays refused, whatever else is not known.
    let verdict = match parsed {
        Err(()) => Verdict::Refused,
        Ok(()) => parser.verdict.max(parser.scanner.verdict),
    };
    let embeds = parser.embed && has_embed_comment(src);
    Head {
        verdict,
        cgo_lines: parser.cgo_lines,
        embeds,
    }
}

impl PartialOrd for Verdict {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Verdict {
    /// Refused above unknown above fine: one sure refusal refuses, what is not
    /// known may be either.
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        let rank = |v: &Verdict| match v {
            Verdict::Fine => 0,
            Verdict::Unknown => 1,
            Verdict::Refused => 2,
        };
        rank(self).cmp(&rank(other))
    }
}

/// True when the file has a `//go:embed` comment that `go` may read: it scans the
/// whole file for them. Also one in a string here, which `go` skips.
fn has_embed_comment(src: &[u8]) -> bool {
    let needle = b"//go:embed";
    src.windows(needle.len() + 1)
        .any(|w| w.starts_with(needle) && matches!(w[needle.len()], b' ' | b'\t'))
}

/// Why `go`'s reader of a head stops.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Fault {
    Syntax,
    Nul,
}

/// The reader of a head of `cmd/go` (`importReader`), byte for byte.
struct Reader<'s> {
    src: &'s [u8],
    at: usize,
    peek: u8,
    fault: Option<Fault>,
    eof: bool,
}

fn is_ident(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_' || c >= 0x80
}

impl Reader<'_> {
    fn read_byte(&mut self) -> u8 {
        let Some(&c) = self.src.get(self.at) else {
            self.eof = true;
            return 0;
        };
        self.at += 1;
        if c == 0 && self.fault.is_none() {
            self.fault = Some(Fault::Nul);
        }
        c
    }

    fn syntax_error(&mut self) {
        if self.fault.is_none() {
            self.fault = Some(Fault::Syntax);
        }
    }

    fn peek_byte(&mut self, skip_space: bool) -> u8 {
        if self.fault.is_some() {
            return 0;
        }
        let mut c = self.peek;
        if c == 0 {
            c = self.read_byte();
        }
        while self.fault.is_none() && !self.eof {
            if skip_space {
                match c {
                    b' ' | 0x0c | b'\t' | b'\r' | b'\n' | b';' => {
                        c = self.read_byte();
                        continue;
                    }
                    b'/' => {
                        c = self.read_byte();
                        if c == b'/' {
                            while c != b'\n' && self.fault.is_none() && !self.eof {
                                c = self.read_byte();
                            }
                        } else if c == b'*' {
                            let mut c1 = 0;
                            while (c != b'*' || c1 != b'/') && self.fault.is_none() {
                                if self.eof {
                                    self.syntax_error();
                                }
                                (c, c1) = (c1, self.read_byte());
                            }
                        } else {
                            self.syntax_error();
                        }
                        c = self.read_byte();
                        continue;
                    }
                    _ => {}
                }
            }
            break;
        }
        self.peek = c;
        c
    }

    fn next_byte(&mut self, skip_space: bool) -> u8 {
        let c = self.peek_byte(skip_space);
        self.peek = 0;
        c
    }

    fn read_keyword(&mut self, keyword: &[u8]) {
        self.peek_byte(true);
        for &k in keyword {
            if self.next_byte(false) != k {
                self.syntax_error();
                return;
            }
        }
        if is_ident(self.peek_byte(false)) {
            self.syntax_error();
        }
    }

    fn read_ident(&mut self) {
        if !is_ident(self.peek_byte(true)) {
            self.syntax_error();
            return;
        }
        while is_ident(self.peek_byte(false)) {
            self.peek = 0;
        }
    }

    fn read_string(&mut self) {
        match self.next_byte(true) {
            b'`' => {
                while self.fault.is_none() {
                    if self.next_byte(false) == b'`' {
                        break;
                    }
                    if self.eof {
                        self.syntax_error();
                    }
                }
            }
            b'"' => {
                while self.fault.is_none() {
                    let c = self.next_byte(false);
                    if c == b'"' {
                        break;
                    }
                    if self.eof || c == b'\n' {
                        self.syntax_error();
                    }
                    if c == b'\\' {
                        self.next_byte(false);
                    }
                }
            }
            _ => self.syntax_error(),
        }
    }

    fn read_import(&mut self) {
        let c = self.peek_byte(true);
        if c == b'.' {
            self.peek = 0;
        } else if is_ident(c) {
            self.read_ident();
        }
        self.read_string();
    }
}

/// Where `go` stops reading the head (`readGoInfo`): behind the imports, before
/// the byte that told it to stop.
fn head_end(src: &[u8], start: usize) -> Result<usize, Fault> {
    let mut r = Reader {
        src,
        at: start,
        peek: 0,
        fault: None,
        eof: false,
    };
    r.read_keyword(b"package");
    r.read_ident();
    while r.peek_byte(true) == b'i' {
        r.read_keyword(b"import");
        if r.peek_byte(true) == b'(' {
            r.next_byte(false);
            while r.peek_byte(true) != b')' && r.fault.is_none() {
                r.read_import();
            }
            r.next_byte(false);
        } else {
            r.read_import();
        }
    }
    match r.fault {
        Some(fault) => Err(fault),
        None if r.eof => Ok(r.at),
        None => Ok(r.at - 1),
    }
}

/// A token of `go/scanner`, as far as a head needs one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Kind {
    #[default]
    Eof,
    Comment,
    Semi,
    Ident,
    Package,
    Import,
    /// Any other keyword.
    Keyword,
    Str,
    LParen,
    RParen,
    Period,
}

#[derive(Debug, Clone, Default)]
struct Token {
    kind: Kind,
    line: u32,
    /// The line it ends on: a comment or a raw string may have several.
    end_line: u32,
    /// Of a comment its text, of a string its value.
    text: String,
    /// Of a string: an escape, whose value is not worked out here.
    escaped: bool,
}

const KEYWORDS: [&str; 25] = [
    "break",
    "case",
    "chan",
    "const",
    "continue",
    "default",
    "defer",
    "else",
    "fallthrough",
    "for",
    "func",
    "go",
    "goto",
    "if",
    "import",
    "interface",
    "map",
    "package",
    "range",
    "return",
    "select",
    "struct",
    "switch",
    "type",
    "var",
];

/// `go/scanner` on the text of a head. Anything that the grammar of a head has no
/// place for refuses it, as the parser would.
struct Scanner<'s> {
    text: &'s str,
    at: usize,
    line: u32,
    insert_semi: bool,
    /// A `;` that a `/* */` comment with a line break stands for.
    semi_at: Option<u32>,
    verdict: Verdict,
}

impl Scanner<'_> {
    fn peek(&self) -> Option<char> {
        self.text[self.at..].chars().next()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.at += c.len_utf8();
        match c {
            '\n' => self.line += 1,
            // `go/scanner` refuses a byte order mark but at the start.
            '\u{feff}' => self.refuse(),
            _ => {}
        }
        Some(c)
    }

    fn refuse(&mut self) {
        self.verdict = self.verdict.max(Verdict::Refused);
    }

    fn token(&mut self, kind: Kind, line: u32) -> Token {
        Token {
            kind,
            line,
            end_line: self.line,
            ..Token::default()
        }
    }

    fn next(&mut self) -> Token {
        if let Some(line) = self.semi_at.take() {
            return self.token(Kind::Semi, line);
        }
        loop {
            match self.peek() {
                Some(' ' | '\t' | '\r') => {}
                Some('\n') if !self.insert_semi => {}
                _ => break,
            }
            self.bump();
        }
        let line = self.line;
        let Some(c) = self.peek() else {
            return match std::mem::take(&mut self.insert_semi) {
                true => self.token(Kind::Semi, line),
                false => self.token(Kind::Eof, line),
            };
        };
        let insert_semi = std::mem::take(&mut self.insert_semi);
        match c {
            '\n' => {
                self.bump();
                self.token(Kind::Semi, line)
            }
            '/' if matches!(self.text.as_bytes()[self.at..].get(1), Some(b'/' | b'*')) => {
                self.insert_semi = insert_semi;
                self.comment(line)
            }
            c if c.is_ascii_alphabetic() || c == '_' || (!c.is_ascii() && c.is_alphabetic()) => self.ident(line),
            '"' => {
                self.insert_semi = true;
                self.string(line)
            }
            '`' => {
                self.insert_semi = true;
                self.raw_string(line)
            }
            '(' => {
                self.bump();
                self.token(Kind::LParen, line)
            }
            ')' => {
                self.bump();
                self.insert_semi = true;
                self.token(Kind::RParen, line)
            }
            ';' => {
                self.bump();
                let mut token = self.token(Kind::Semi, line);
                token.text = ";".into();
                token
            }
            '.' if !self.text[self.at + 1..].starts_with(|c: char| c.is_ascii_digit() || c == '.') => {
                self.bump();
                self.token(Kind::Period, line)
            }
            // A number, a character, an operator, or what is no token: none has a
            // place in a head.
            _ => {
                self.refuse();
                self.at = self.text.len();
                self.token(Kind::Eof, line)
            }
        }
    }

    fn ident(&mut self, line: u32) -> Token {
        let from = self.at;
        while let Some(c) = self.peek() {
            match c {
                c if c.is_ascii_alphanumeric() || c == '_' => {}
                // `go` takes a letter or a decimal digit of Unicode; what this takes
                // for one may be another character to it.
                c if !c.is_ascii() && c.is_alphanumeric() => self.verdict = Verdict::Unknown,
                _ => break,
            }
            self.bump();
        }
        let word = &self.text[from..self.at];
        let kind = match word {
            "package" => Kind::Package,
            "import" => Kind::Import,
            _ if KEYWORDS.contains(&word) => Kind::Keyword,
            _ => Kind::Ident,
        };
        self.insert_semi = kind == Kind::Ident || matches!(word, "break" | "continue" | "fallthrough" | "return");
        let mut token = self.token(kind, line);
        token.text = word.to_string();
        token
    }

    fn comment(&mut self, line: u32) -> Token {
        let from = self.at;
        self.bump();
        let block = self.bump() == Some('*');
        let mut newline = None;
        if block {
            loop {
                match self.bump() {
                    None => {
                        self.refuse();
                        break;
                    }
                    Some('\n') if newline.is_none() => newline = Some(self.line - 1),
                    Some('*') if self.peek() == Some('/') => {
                        self.bump();
                        break;
                    }
                    _ => {}
                }
            }
        } else {
            while self.peek().is_some_and(|c| c != '\n') {
                self.bump();
            }
        }
        if let (true, Some(at)) = (self.insert_semi, newline) {
            self.insert_semi = false;
            self.semi_at = Some(at);
        }
        let mut token = self.token(Kind::Comment, line);
        token.text = self.text[from..self.at].replace('\r', "");
        token
    }

    fn string(&mut self, line: u32) -> Token {
        self.bump();
        let mut value = String::new();
        let mut escaped = false;
        loop {
            match self.peek() {
                None | Some('\n') => {
                    self.refuse();
                    break;
                }
                Some('"') => {
                    self.bump();
                    break;
                }
                Some('\\') => {
                    self.bump();
                    escaped = true;
                    if !self.escape() {
                        self.refuse();
                    }
                }
                Some(c) => {
                    self.bump();
                    value.push(c);
                }
            }
        }
        let mut token = self.token(Kind::Str, line);
        token.text = value;
        token.escaped = escaped;
        token
    }

    /// An escape behind `\` in a string in double quotes (`scanEscape`): false
    /// when `go` refuses it.
    fn escape(&mut self) -> bool {
        let (digits, base, max) = match self.peek() {
            Some('a' | 'b' | 'f' | 'n' | 'r' | 't' | 'v' | '\\' | '"') => {
                self.bump();
                return true;
            }
            Some('0'..='7') => (3, 8, 255),
            Some('x') => (2, 16, 255),
            Some('u') => (4, 16, 0x10ffff),
            Some('U') => (8, 16, 0x10ffff),
            _ => return false,
        };
        if base == 16 {
            self.bump();
        }
        let mut value: u32 = 0;
        for _ in 0..digits {
            let Some(digit) = self.peek().and_then(|c| c.to_digit(base)) else {
                return false;
            };
            self.bump();
            value = value * base + digit;
        }
        value <= max && !(0xd800..0xe000).contains(&value)
    }

    fn raw_string(&mut self, line: u32) -> Token {
        self.bump();
        let mut value = String::new();
        loop {
            match self.bump() {
                None => {
                    self.refuse();
                    break;
                }
                Some('`') => break,
                Some('\r') => {}
                Some(c) => value.push(c),
            }
        }
        let mut token = self.token(Kind::Str, line);
        token.text = value;
        token
    }
}

/// `go/parser` on a head (`ImportsOnly`), with the comments in front of tokens as
/// it finds them (`leadComment`).
struct Parser<'s> {
    scanner: Scanner<'s>,
    token: Token,
    lead: Option<Vec<String>>,
    verdict: Verdict,
    cgo_lines: Vec<String>,
    /// True when it imports `embed`.
    embed: bool,
}

impl Parser<'_> {
    fn next(&mut self) {
        self.lead = None;
        let previous = self.token.line;
        self.token = self.scanner.next();
        if self.token.kind != Kind::Comment {
            return;
        }
        if self.token.line == previous {
            // A comment on the line of the token before: none in front of the next.
            self.group(0);
        }
        let mut end = None;
        while self.token.kind == Kind::Comment {
            let (group, end_line) = self.group(1);
            end = Some((group, end_line));
        }
        if let Some((group, end_line)) = end {
            if end_line + 1 == self.token.line {
                self.lead = Some(group);
            }
        }
    }

    /// Comments with at most `n` lines between them (`consumeCommentGroup`).
    fn group(&mut self, n: u32) -> (Vec<String>, u32) {
        let mut list = Vec::new();
        let mut end_line = self.token.line;
        while self.token.kind == Kind::Comment && self.token.line <= end_line + n {
            end_line = self.token.end_line;
            list.push(std::mem::take(&mut self.token.text));
            self.token = self.scanner.next();
        }
        (list, end_line)
    }

    fn expect_semi(&mut self) -> Result<(), ()> {
        match self.token.kind {
            Kind::RParen => Ok(()),
            Kind::Semi => {
                self.next();
                Ok(())
            }
            _ => Err(()),
        }
    }

    fn file(&mut self) -> Result<(), ()> {
        self.next();
        if self.token.kind != Kind::Package {
            return Err(());
        }
        self.next();
        if self.token.kind != Kind::Ident {
            return Err(());
        }
        self.next();
        self.expect_semi()?;
        while self.token.kind == Kind::Import {
            let doc = self.lead.take();
            self.next();
            if self.token.kind == Kind::LParen {
                self.next();
                let mut specs = Vec::new();
                while !matches!(self.token.kind, Kind::RParen | Kind::Eof) {
                    let spec_doc = self.lead.take();
                    specs.push((self.spec()?, spec_doc));
                }
                if self.token.kind != Kind::RParen {
                    return Err(());
                }
                self.next();
                self.expect_semi()?;
                let alone = specs.len() == 1;
                for (path, spec_doc) in specs {
                    let doc = spec_doc.or_else(|| doc.clone().filter(|_| alone));
                    self.saw(&path, doc);
                }
            } else {
                let path = self.spec()?;
                self.saw(&path, doc);
            }
        }
        Ok(())
    }

    /// An import: an optional name, then the path.
    fn spec(&mut self) -> Result<String, ()> {
        if matches!(self.token.kind, Kind::Ident | Kind::Period) {
            self.next();
        }
        if self.token.kind != Kind::Str {
            return Err(());
        }
        let (path, escaped) = (std::mem::take(&mut self.token.text), self.token.escaped);
        self.next();
        self.expect_semi()?;
        match escaped {
            true => self.verdict = Verdict::Unknown,
            false => self.verdict = self.verdict.max(import_path(&path)),
        }
        Ok(match escaped {
            true => String::new(),
            false => path,
        })
    }

    fn saw(&mut self, path: &str, doc: Option<Vec<String>>) {
        self.embed |= path == "embed";
        if path == "C" {
            self.cgo_lines
                .extend(doc.iter().flatten().flat_map(|c| comment_lines(c)));
        }
    }
}

/// What `go` makes of an import path in a head (`isValidImport`).
fn import_path(path: &str) -> Verdict {
    const ILLEGAL: &str = "!\"#$%&'()*,:;<=>?[\\]^{|}`";
    if path.is_empty()
        || path
            .chars()
            .any(|c| c.is_ascii() && (!c.is_ascii_graphic() || ILLEGAL.contains(c)))
    {
        return Verdict::Refused;
    }
    match path.is_ascii() {
        true => Verdict::Fine,
        false => Verdict::Unknown,
    }
}

/// The lines of a comment as `CommentGroup.Text` gives them, trimmed.
fn comment_lines(comment: &str) -> Vec<String> {
    let text = match comment.strip_prefix("//") {
        Some(line) => line,
        None => comment
            .strip_prefix("/*")
            .and_then(|c| c.strip_suffix("*/"))
            .unwrap_or(""),
    };
    text.split('\n').map(|line| line.trim().to_string()).collect()
}

/// What `go` makes of the `#cgo` lines of a file on one system (`saveCgo`), and
/// with cgo on also of their flags, as it checks them when it builds
/// (`checkCompilerFlags`, `checkLinkerFlags`): a flag that is not one of the few
/// known here may be refused. `holds` says whether a word in front of the verb
/// holds there.
pub(crate) fn cgo_lines(lines: &[String], holds: impl Fn(&str) -> Option<bool>, cgo: bool) -> Verdict {
    let mut verdict = Verdict::Fine;
    for line in lines {
        let line = line.trim();
        if !(line.starts_with("#cgo") && matches!(line.as_bytes().get(4), Some(b' ' | b'\t'))) {
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() == 3 && matches!(fields[1], "nocallback" | "noescape") {
            continue;
        }
        let Some((head, said)) = line[4..].trim().split_once(':') else {
            return Verdict::Refused;
        };
        let words: Vec<&str> = head.split_whitespace().collect();
        let Some((verb, conditions)) = words.split_last() else {
            return Verdict::Refused;
        };
        if !conditions.is_empty() {
            let each: Vec<Option<bool>> = conditions.iter().map(|c| holds(c)).collect();
            let any = match (each.contains(&Some(true)), each.contains(&None)) {
                (true, _) => Some(true),
                (false, true) => None,
                (false, false) => Some(false),
            };
            match any {
                Some(false) => continue,
                // Whether `go` reads the line: what it finds there is not sure.
                None => {
                    verdict = verdict.max(Verdict::Unknown.min(line_verdict(said, verb, cgo)));
                    continue;
                }
                Some(true) => {}
            }
        }
        verdict = verdict.max(line_verdict(said, verb, cgo));
    }
    verdict
}

/// What `go` makes of what a `#cgo` line says behind its colon, with `verb` in
/// front of it.
fn line_verdict(said: &str, verb: &str, cgo: bool) -> Verdict {
    let mut verdict = Verdict::Fine;
    let Some(args) = split_quoted(said) else {
        return Verdict::Refused;
    };
    for arg in &args {
        match arg.split("${SRCDIR}").collect::<Vec<_>>()[..] {
            [whole] if !safe_cgo_name(whole) => return Verdict::Refused,
            [_] => {}
            ref chunks if chunks.iter().any(|c| !c.is_empty() && !safe_cgo_name(c)) => return Verdict::Refused,
            // Whether the folder of the package is fit to stand there.
            _ => verdict = Verdict::Unknown,
        }
    }
    let fine = match verb {
        "CFLAGS" | "CPPFLAGS" | "CXXFLAGS" | "FFLAGS" => compiler_flags(&args),
        "LDFLAGS" => linker_flags(&args),
        "pkg-config" => args.iter().all(|a| a == "--" || pkg_config_name(a)),
        _ => return Verdict::Refused,
    };
    match cgo && !fine {
        true => verdict.max(Verdict::Unknown),
        false => verdict,
    }
}

/// `splitQuoted` of `go/build`: None for an open quote or escape.
fn split_quoted(said: &str) -> Option<Vec<String>> {
    let mut args = Vec::new();
    let mut arg = String::new();
    let (mut escaped, mut quoted, mut quote) = (false, false, None);
    for c in said.chars() {
        if escaped {
            escaped = false;
        } else if c == '\\' {
            escaped = true;
            continue;
        } else if let Some(q) = quote {
            if c == q {
                quote = None;
                continue;
            }
        } else if c == '"' || c == '\'' {
            quoted = true;
            quote = Some(c);
            continue;
        } else if c.is_whitespace() {
            if quoted || !arg.is_empty() {
                quoted = false;
                args.push(std::mem::take(&mut arg));
            }
            continue;
        }
        arg.push(c);
    }
    if quoted || !arg.is_empty() {
        args.push(arg);
    }
    (quote.is_none() && !escaped).then_some(args)
}

/// `safeCgoName` of `go/build`.
fn safe_cgo_name(s: &str) -> bool {
    const SAFE: &str = "+-.,/0123456789=ABCDEFGHIJKLMNOPQRSTUVWXYZ_abcdefghijklmnopqrstuvwxyz:$@%! ~^";
    !s.is_empty() && s.bytes().all(|b| b >= 0x80 || SAFE.as_bytes().contains(&b))
}

/// `SafeArg` of `cmd/go`.
fn safe_arg(s: &str) -> bool {
    s.bytes()
        .next()
        .is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'_' | b'/') || c >= 0x80)
}

fn c_name(s: &str) -> bool {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `[^@\-].*`: a first character that is neither `@` nor `-`.
fn plain(s: &str) -> bool {
    s.chars().next().is_some_and(|c| c != '@' && c != '-')
}

fn pic(s: &str) -> bool {
    matches!(s, "pic" | "PIC" | "pie" | "PIE")
}

/// Flags of the C compiler that `go` surely allows: a few common ones.
fn compiler_flags(args: &[String]) -> bool {
    let one = |a: &str| {
        if a.starts_with("-gen-") || a.starts_with("-gnat") {
            return false;
        }
        if let Some(rest) = a.strip_prefix("-D") {
            let (name, value) = rest.split_once('=').map_or((rest, None), |(n, v)| (n, Some(v)));
            return c_name(name) && value.is_none_or(|v| !v.contains(['@', '-']));
        }
        if let Some(rest) = a.strip_prefix("-U") {
            return c_name(rest);
        }
        if let Some(rest) = a.strip_prefix("-std=").or_else(|| a.strip_prefix("--std=")) {
            return plain(rest);
        }
        if let Some(rest) = a.strip_prefix("-f") {
            return pic(rest.strip_prefix("no-").unwrap_or(rest));
        }
        // `go` writes a relative folder from the folder of the package.
        if let Some(rest) = a.strip_prefix("-I") {
            return !rest.is_empty();
        }
        if let Some(rest) = a.strip_prefix("-W") {
            return rest.is_empty() || !rest.contains(['@', ',']);
        }
        if let Some(rest) = a.strip_prefix("-O").or_else(|| a.strip_prefix("-g")) {
            return rest.is_empty() || plain(rest);
        }
        matches!(a, "-pthread" | "-w" | "-m64" | "-ansi")
    };
    with_next(args, one, |flag, next| match flag {
        "-I" => true,
        "-D" | "-U" | "-F" | "-framework" | "-include" | "-isysroot" | "-isystem" | "-arch" => safe_arg(next),
        _ => false,
    })
}

/// Flags of the linker that `go` surely allows: a few common ones.
fn linker_flags(args: &[String]) -> bool {
    let refused = |a: &str| {
        matches!(
            a,
            "-lto_library" | "-lazy_library" | "-lazy_framework" | "-load_hidden" | "-library" | "-library-path"
        ) || a.starts_with("-library=")
            || a.starts_with("-library-path=")
            || a.starts_with("-gen-")
            || a.starts_with("-gnat")
    };
    let library =
        |name: &str| !name.is_empty() && !name.starts_with(['@', '-']) && !name.contains([':', '=', '/', '\\']);
    let one = |a: &str| {
        if refused(a) {
            return false;
        }
        if let Some(rest) = a.strip_prefix("-l") {
            return library(rest);
        }
        if let Some(rest) = a.strip_prefix("-L") {
            return !rest.is_empty();
        }
        if let Some(rest) = a.strip_prefix("-f") {
            return pic(rest.strip_prefix("no-").unwrap_or(rest));
        }
        if let Some(rest) = a.strip_prefix("-O").or_else(|| a.strip_prefix("-g")) {
            return rest.is_empty() || plain(rest);
        }
        pic(a.trim_start_matches('-')) && a.starts_with('-') && !a.starts_with("--")
            || matches!(a, "-pthread" | "-Wl,--as-needed" | "-Wl,--no-as-needed")
    };
    with_next(args, one, |flag, next| match flag {
        "-l" => safe_arg(next) && library(next) && !refused(&format!("-l{next}")),
        "-L" => true,
        "-F" | "-framework" | "-isysroot" | "-arch" => safe_arg(next),
        _ => false,
    })
}

/// Each flag alone, or a flag with the word behind it.
fn with_next(args: &[String], one: impl Fn(&str) -> bool, pair: impl Fn(&str, &str) -> bool) -> bool {
    let mut at = 0;
    while let Some(arg) = args.get(at) {
        if one(arg) {
            at += 1;
        } else if args.get(at + 1).is_some_and(|next| pair(arg, next)) {
            at += 2;
        } else {
            return false;
        }
    }
    true
}

/// A name for `pkg-config` that `go` surely allows; flags are left to it.
fn pkg_config_name(name: &str) -> bool {
    safe_arg(name)
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'+' | b'.'))
        && !name.contains("..")
        && !name.to_ascii_lowercase().ends_with(".pc")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn verdict(src: &str) -> Verdict {
        read(src.as_bytes()).verdict
    }

    #[test]
    fn a_head_that_go_reads() {
        for fine in [
            "package a\n",
            "package a",
            "\u{feff}package a\n",
            "// doc\npackage a\n\nimport \"x\"\n\nfunc f() {}\n",
            "package a; import \"x\"; import (\"y\"; z \"z\"); func f() {}",
            "package a\nimport (\n\t\"x\"\n\t. \"y\"\n\t_ \"z\"\n)\n",
            "package a\nimport `x`\n",
            "package a\nimport \"x\" // ok\n/* done */\n",
            "package a\nimport \"x\"\n\nvar s = \"\\q\x00\"\n",
            "package a\n// caf\u{e9}\nimport \"x\"\n",
            "package a\nimport (\"x\");\n",
            "package a\nimport \"x\"\n\u{feff}",
        ] {
            assert_eq!(verdict(fine), Verdict::Fine, "{fine:?}");
        }
        for refused in [
            "",
            "func f() {}\n",
            ";package a\n",
            "package a import \"x\"\n",
            "package a\nimport (\"x\" \"y\")\n",
            "package a\nimport \"a b\"\n",
            "package a\nimport \"\"\n",
            "package a\nimport \"a\\q\"\n",
            "package a\nimport \"a\\400\"\n",
            "package a\nimport \"a\\uD800\"\n",
            "package a\nimport 1\n",
            "package a\x0c\nimport \"x\"\n",
            "package a\n// a\u{feff}b\nimport \"x\"\n",
            "package a\n/* open\nimport \"x\"\n",
            "package\nimport \"x\"\n",
            "package a\n\x00",
            "package a\nimport \"x\"\n// \x00\nfunc f() {}\n",
        ] {
            assert_eq!(verdict(refused), Verdict::Refused, "{refused:?}");
        }
        let broken = read(b"package a\n// \xff\nimport \"x\"\n");
        assert_eq!(broken.verdict, Verdict::Refused);
        // Bytes behind the imports are for the compiler: `go` stops reading at the
        // second path here.
        assert_eq!(verdict("package a\nimport \"x\" \"y\"\n"), Verdict::Fine);
        // Bytes behind the imports are for the compiler.
        assert_eq!(
            read(b"package a\nimport \"x\"\nfunc f() { \xff }\n").verdict,
            Verdict::Fine
        );
        for unknown in [
            "package \u{e9}t\u{e9}\n",
            "package a\nimport \"\\x61\"\n",
            "package a\nimport \"caf\u{e9}\"\n",
        ] {
            assert_eq!(verdict(unknown), Verdict::Unknown, "{unknown:?}");
        }
    }

    #[test]
    fn the_comment_in_front_of_import_c_has_the_cgo_lines() {
        let head = read(b"package a\n\n// #cgo LDFLAGS: -lm\n// #include <math.h>\nimport \"C\"\n");
        assert_eq!(head.cgo_lines, ["#cgo LDFLAGS: -lm", "#include <math.h>"]);
        let grouped = read(b"package a\n\nimport (\n\t\"fmt\"\n\n\t/*\n\t#cgo CFLAGS: -O2\n\t*/\n\t\"C\"\n)\n");
        assert_eq!(grouped.cgo_lines, ["", "#cgo CFLAGS: -O2", ""]);
        // A blank line between: no comment in front of it.
        let apart = read(b"package a\n\n// #cgo LDFLAGS: -lm\n\nimport \"C\"\n");
        assert!(apart.cgo_lines.is_empty());
        // The comment in front of `import (` counts only for one import.
        let one = read(b"package a\n\n// #cgo LDFLAGS: -lm\nimport (\n\t\"C\"\n)\n");
        assert_eq!(one.cgo_lines, ["#cgo LDFLAGS: -lm"]);
        let two = read(b"package a\n\n// #cgo LDFLAGS: -lm\nimport (\n\t\"C\"\n\t\"fmt\"\n)\n");
        assert!(two.cgo_lines.is_empty());
    }

    #[test]
    fn a_file_embeds_only_with_import_embed() {
        let src = "package a\n\nimport _ \"embed\"\n\n//go:embed data.txt\nvar data string\n";
        assert!(read(src.as_bytes()).embeds);
        let without = "package a\n\n//go:embed data.txt\nvar data string\n";
        assert!(!read(without.as_bytes()).embeds);
    }

    #[test]
    fn cgo_lines_as_go_checks_them() {
        let lines = |text: &str| text.lines().map(str::to_string).collect::<Vec<_>>();
        let on = |text: &str| cgo_lines(&lines(text), |c| Some(c == "linux"), true);
        let off = |text: &str| cgo_lines(&lines(text), |c| Some(c == "linux"), false);
        for fine in [
            "#cgo LDFLAGS: -lm",
            "#cgo CFLAGS: -O2 -Wall -DNAME=1 -I include -std=c99",
            "#cgo linux LDFLAGS: -L/usr/lib -lfoo -pthread",
            "#cgo windows BADVERB: x",
            "#cgo noescape f",
            "#cgo pkg-config: sqlite3",
            "#include <stdio.h>",
            "#cgo_x LDFLAGS: whatever",
        ] {
            assert_eq!(on(fine), Verdict::Fine, "{fine:?}");
        }
        for refused in [
            "#cgo BADVERB: -x",
            "#cgo CFLAGS -O2",
            "#cgo : -O2",
            "#cgo CFLAGS: \"-O2",
            "#cgo CFLAGS: -O2 \\",
            "#cgo linux BADVERB: x",
            "#cgo CFLAGS: -I(x)",
            "#cgo LDFLAGS: ''",
        ] {
            assert_eq!(off(refused), Verdict::Refused, "{refused:?}");
            assert_eq!(on(refused), Verdict::Refused, "{refused:?}");
        }
        // Flags matter only where cgo builds; the folder of `${SRCDIR}` is not known.
        for maybe in [
            "#cgo CFLAGS: -fplugin=x.so",
            "#cgo LDFLAGS: -Wl,-rpath,/x",
            "#cgo LDFLAGS: -lto_library",
        ] {
            assert_eq!(on(maybe), Verdict::Unknown, "{maybe:?}");
            assert_eq!(off(maybe), Verdict::Fine, "{maybe:?}");
        }
        assert_eq!(off("#cgo LDFLAGS: -L${SRCDIR}/lib"), Verdict::Unknown);
    }
}
