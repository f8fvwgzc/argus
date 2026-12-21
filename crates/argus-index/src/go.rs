//! What a Go file imports, and what `go.mod` and `go.work` say about where the
//! path of an import starts. All are import sites: the resolver finds the folder
//! of a package with them together.
//!
//! | file      | `module`                | `name`    | `alias`                                 |
//! |-----------|-------------------------|-----------|-----------------------------------------|
//! | `*.go`    | the path                | `*`       | the name that is written, `.` or `_`    |
//! | `*.go`    | the path                |           | the name the path suggests              |
//! | `*.go`    | its own package         | `package` | `_`                                     |
//! | `go.mod`  | the path it gives       | `module`  |                                         |
//! | `go.mod`  | the path it requires    | `require` | the version                             |
//! | `go.mod`  | `path@version`          | `exclude` |                                         |
//! | both      | the version of Go       | `go`      |                                         |
//! | both      | the path it replaces    | `replace` | the folder, or `path@version` elsewhere |
//! | `go.work` | the place of the line   | `use`     | the folder of a module of the workspace |
//! | both      |                         | `unread`  | `main` when `go` reads it as no main    |
//!
//! A `replace` line for one version has `path@version` as its path. A folder is
//! written as it stands. Versions are written as `go` writes them (`v1.2.0` of
//! `v1.2`). `unread` stands for what `go` refuses in the file (or what is not read
//! here): `go` then builds nothing with it. Of a `go.mod`, `go` reads less when the
//! module is one that another requires: `main` says it refuses the file only as the
//! module it runs in.

use crate::go_head::{self, Head, Verdict};
use crate::stacks::go_package_name;
use argus_core::go::{
    self, Built, ALONE, AS_MAIN, CONFIGS, EXCLUDE, GO, MODULE, PACKAGE, REPLACE, REQUIRE, UNREAD, USE,
};
use argus_core::{stable_id, ImportSite};

fn site(file: &str, module: &str, name: &str, alias: &str) -> ImportSite {
    ImportSite {
        id: stable_id(&["import", file, module, name, alias]),
        file_path: file.to_string(),
        module: module.to_string(),
        name: name.to_string(),
        alias: alias.to_string(),
    }
}

/// A piece of the head of a file, where its imports are.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Piece<'s> {
    Word(&'s str),
    Text(&'s str),
    Sign(char),
}

/// The pieces of `src` from `at` on, without spaces and comments.
struct Pieces<'s> {
    src: &'s str,
    at: usize,
}

impl<'s> Iterator for Pieces<'s> {
    type Item = Piece<'s>;

    fn next(&mut self) -> Option<Piece<'s>> {
        loop {
            let rest = &self.src[self.at..];
            let skipped = match rest {
                _ if rest.starts_with("//") => rest.find('\n').unwrap_or(rest.len()),
                _ if rest.starts_with("/*") => rest.find("*/").map_or(rest.len(), |end| end + 2),
                _ => {
                    rest.len()
                        - rest
                            .trim_start_matches(|c: char| c.is_whitespace() || c == '\u{feff}')
                            .len()
                }
            };
            if skipped == 0 {
                break;
            }
            self.at += skipped;
        }
        let rest = &self.src[self.at..];
        let first = rest.chars().next()?;
        let in_word = |c: char| c.is_alphanumeric() || c == '_';
        let (piece, length) = match first {
            '"' | '`' => {
                let text = rest[1..].split(first).next().unwrap_or("");
                (Piece::Text(text), (text.len() + 2).min(rest.len()))
            }
            c if in_word(c) => {
                let word = rest.split(|c: char| !in_word(c)).next().unwrap_or(rest);
                (Piece::Word(word), word.len())
            }
            c => (Piece::Sign(c), c.len_utf8()),
        };
        self.at += length;
        Some(piece)
    }
}

/// The imports of a file, and the byte at which its own code starts. The first
/// site says what the file calls its package, and when `go` builds it.
pub(crate) fn imports(path: &str, src: &str, raw: &[u8]) -> (Vec<ImportSite>, usize) {
    let mut pieces = Pieces { src, at: 0 };
    let mut found = Vec::new();
    let mut own = None;
    let code = loop {
        let start = pieces.at;
        match pieces.next() {
            Some(Piece::Word("package")) if own.is_none() && found.is_empty() => match pieces.next() {
                Some(Piece::Word(name)) => own = Some(name),
                _ => break start,
            },
            Some(Piece::Word("import")) => {
                let mut open = false;
                let mut alias = None;
                for piece in pieces.by_ref() {
                    match piece {
                        Piece::Sign('(') => open = true,
                        Piece::Sign(')') => break,
                        Piece::Sign('.') => alias = Some("."),
                        Piece::Word(word) => alias = Some(word),
                        Piece::Sign(_) => {}
                        Piece::Text(package) => {
                            found.push(match alias.take() {
                                Some(written) => site(path, package, "*", written),
                                None => site(path, package, "", go_package_name(package)),
                            });
                            if !open {
                                break;
                            }
                        }
                    }
                }
            }
            Some(Piece::Sign(';')) if own.is_some() => {}
            // Imports stand before everything else.
            _ => break start,
        }
    };
    let uses_cgo = found.iter().any(|site: &ImportSite| site.module == "C");
    let states = built_states(path, src, &go_head::read(raw), own, uses_cgo);
    found.insert(0, site(path, own.unwrap_or(""), PACKAGE, &go::built_alias(states)));
    (found, code)
}

/// The systems of `go` that a file name can say, and those of them of the Unix kind.
const SYSTEMS: [&str; 18] = [
    "aix",
    "android",
    "darwin",
    "dragonfly",
    "freebsd",
    "hurd",
    "illumos",
    "ios",
    "js",
    "linux",
    "nacl",
    "netbsd",
    "openbsd",
    "plan9",
    "solaris",
    "wasip1",
    "windows",
    "zos",
];
const UNIX: [&str; 12] = [
    "aix",
    "android",
    "darwin",
    "dragonfly",
    "freebsd",
    "hurd",
    "illumos",
    "ios",
    "linux",
    "netbsd",
    "openbsd",
    "solaris",
];
const ARCHITECTURES: [&str; 24] = [
    "386",
    "amd64",
    "amd64p32",
    "arm",
    "armbe",
    "arm64",
    "arm64be",
    "loong64",
    "mips",
    "mipsle",
    "mips64",
    "mips64le",
    "mips64p32",
    "mips64p32le",
    "ppc",
    "ppc64",
    "ppc64le",
    "riscv",
    "riscv64",
    "s390",
    "s390x",
    "sparc",
    "sparc64",
    "wasm",
];

/// True when `go` takes the tag `tag` as true for `system` on `architecture`, with
/// cgo on or off, as the Go of [`go::LISTED_GO`] does without `-tags`. `None` for a
/// tag that depends on how `go` is set up: `goexperiment.*`.
fn tag_holds(tag: &str, (system, architecture): (&str, &str), cgo: bool) -> Option<bool> {
    if tag.starts_with("goexperiment.") {
        return None;
    }
    let release = tag.strip_prefix("go1.").and_then(|minor| minor.parse::<u32>().ok());
    let listed: u32 = go::LISTED_GO
        .split('.')
        .nth(1)
        .and_then(|m| m.parse().ok())
        .unwrap_or(0);
    let level = match architecture {
        "amd64" => "amd64.v1",
        _ => "arm64.v8.0",
    };
    Some(
        tag == system
            || tag == architecture
            || tag == "gc"
            || tag == level
            || (tag == "cgo" && cgo)
            || (tag == "unix" && UNIX.contains(&system))
            || release.is_some_and(|minor| minor >= 1 && minor <= listed && !tag[4..].starts_with('0')),
    )
}

/// A build constraint as `go` reads it: `a && (b || !c)`.
enum Constraint {
    /// A line with a character beyond ASCII: `go` takes a letter or a digit of
    /// Unicode in a tag, and this does not know which those are.
    Unknown,
    Tag(String),
    Not(Box<Constraint>),
    And(Box<Constraint>, Box<Constraint>),
    Or(Box<Constraint>, Box<Constraint>),
}

/// A character of a tag, as `go/build/constraint` takes it, of ASCII.
fn in_tag(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '.'
}

/// What `go`'s parser of a `//go:build` expression is at (`constraint.exprParser`).
struct Expression<'s> {
    text: &'s str,
    at: usize,
    token: &'s str,
    is_tag: bool,
    /// How many terms it has read: `go` refuses more than 1000.
    size: usize,
}

impl<'s> Expression<'s> {
    fn lex(&mut self) -> Option<()> {
        self.is_tag = false;
        let rest = &self.text[self.at..];
        self.at += rest.len() - rest.trim_start_matches([' ', '\t']).len();
        let rest = &self.text[self.at..];
        let size = match rest.chars().next() {
            None => 0,
            Some('(' | ')' | '!') => 1,
            Some(c @ ('&' | '|')) => match rest[1..].starts_with(c) {
                true => 2,
                false => return None,
            },
            Some(_) => {
                let size = rest.find(|c: char| !in_tag(c)).unwrap_or(rest.len());
                if size == 0 {
                    return None;
                }
                self.is_tag = true;
                size
            }
        };
        self.token = &rest[..size];
        self.at += size;
        Some(())
    }

    fn or(&mut self) -> Option<Constraint> {
        let mut x = self.and()?;
        while self.token == "||" {
            x = Constraint::Or(Box::new(x), Box::new(self.and()?));
        }
        Some(x)
    }

    fn and(&mut self) -> Option<Constraint> {
        let mut x = self.not()?;
        while self.token == "&&" {
            x = Constraint::And(Box::new(x), Box::new(self.not()?));
        }
        Some(x)
    }

    fn not(&mut self) -> Option<Constraint> {
        self.size += 1;
        if self.size > 1000 {
            return None;
        }
        self.lex()?;
        if self.token == "!" {
            self.lex()?;
            if self.token == "!" {
                return None;
            }
            return Some(Constraint::Not(Box::new(self.atom()?)));
        }
        self.atom()
    }

    fn atom(&mut self) -> Option<Constraint> {
        if self.token == "(" {
            let x = self.or()?;
            if self.token != ")" {
                return None;
            }
            self.lex()?;
            return Some(x);
        }
        if !self.is_tag {
            return None;
        }
        let tag = self.token;
        self.lex()?;
        Some(Constraint::Tag(tag.to_string()))
    }
}

impl Constraint {
    /// True, false, or not known here.
    fn holds(&self, platform: (&str, &str), cgo: bool) -> Option<bool> {
        match self {
            Constraint::Unknown => None,
            Constraint::Tag(tag) => tag_holds(tag, platform, cgo),
            Constraint::Not(x) => x.holds(platform, cgo).map(|x| !x),
            Constraint::And(a, b) => match (a.holds(platform, cgo), b.holds(platform, cgo)) {
                (Some(false), _) | (_, Some(false)) => Some(false),
                (Some(true), Some(true)) => Some(true),
                _ => None,
            },
            Constraint::Or(a, b) => match (a.holds(platform, cgo), b.holds(platform, cgo)) {
                (Some(true), _) | (_, Some(true)) => Some(true),
                (Some(false), Some(false)) => Some(false),
                _ => None,
            },
        }
    }

    /// The expression of a `//go:build` line, as `constraint.Parse` reads it. None
    /// when `go` refuses it, and with it the package.
    fn parse(line: &str) -> Option<Constraint> {
        let text = line.trim().strip_prefix("//go:build")?.trim();
        if !text.is_ascii() {
            return Some(Constraint::Unknown);
        }
        let mut parser = Expression {
            text,
            at: 0,
            token: "",
            is_tag: false,
            size: 0,
        };
        let found = parser.or()?;
        parser.token.is_empty().then_some(found)
    }

    /// An old `// +build a,!b c` line: any of its options, each all of its tags, as
    /// `constraint.Parse` reads it. None for a line that is none, or that has more
    /// than 100 of them: `go` then skips it.
    fn plus_build(line: &str) -> Option<Constraint> {
        let rest = line.strip_prefix("//")?.trim().strip_prefix("+build")?;
        if !rest.is_empty() && !rest.starts_with(char::is_whitespace) {
            return None;
        }
        let ignore = || Constraint::Tag("ignore".to_string());
        let term = |term: &str| {
            if term.starts_with("!!") || term == "!" {
                return ignore();
            }
            let (negated, tag) = match term.strip_prefix('!') {
                Some(tag) => (true, tag),
                None => (false, term),
            };
            let tag = match !tag.is_empty() && tag.chars().all(in_tag) {
                true => Constraint::Tag(tag.to_string()),
                false => ignore(),
            };
            match negated {
                true => Constraint::Not(Box::new(tag)),
                false => tag,
            }
        };
        let mut size = 0;
        let mut options = Vec::new();
        for option in rest.split_whitespace() {
            let mut terms = option.split(',').map(term);
            let mut all = terms.next()?;
            for next in terms {
                size += 1;
                all = Constraint::And(Box::new(all), Box::new(next));
            }
            options.push(all);
        }
        size += options.len().saturating_sub(1);
        if size > 100 {
            return None;
        }
        let any = options
            .into_iter()
            .reduce(|a, b| Constraint::Or(Box::new(a), Box::new(b)));
        Some(any.unwrap_or_else(ignore))
    }
}

/// True when the name of a file lets `go` build it for `platform`: `x_linux.go`
/// only for Linux, `x_windows_arm64_test.go` only for Windows on ARM.
fn name_fits(path: &str, (system, architecture): (&str, &str)) -> bool {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    let name = name.split('.').next().unwrap_or(name);
    let Some(at) = name.find('_') else {
        return true;
    };
    let mut parts: Vec<&str> = name[at..].split('_').collect();
    if parts.last() == Some(&"test") {
        parts.pop();
    }
    let holds = |tag| tag_holds(tag, (system, architecture), false) == Some(true);
    match parts[..] {
        [.., os, arch] if SYSTEMS.contains(&os) && ARCHITECTURES.contains(&arch) => holds(os) && arch == architecture,
        [.., last] if SYSTEMS.contains(&last) || ARCHITECTURES.contains(&last) => holds(last),
        _ => true,
    }
}

/// What `go` reads in front of the package line of a file (`parseFileHeader`): the
/// run of comments and blank lines up to the last blank line, where `+build` lines
/// count, the `//go:build` line, and whether it says `//go:binary-only-package`.
/// Err when it has two `//go:build` lines.
fn file_header(src: &str) -> Result<(&str, Option<&str>, bool), ()> {
    let content = src.strip_prefix('\u{feff}').unwrap_or(src);
    let (mut end, mut ended, mut in_comment) = (0, false, false);
    let mut go_build = None;
    let mut binary_only = false;
    let mut at = 0;
    'lines: while at < content.len() {
        let rest = &content[at..];
        let (line, next) = match rest.find('\n') {
            Some(i) => (&rest[..i], at + i + 1),
            None => (rest, content.len()),
        };
        at = next;
        let mut line = line.trim();
        if line.is_empty() && !ended {
            end = at;
            continue;
        }
        if !line.starts_with("//") {
            ended = true;
        }
        if !in_comment {
            if let Some(rest) = line.strip_prefix("//go:build") {
                if (rest.is_empty() || rest.starts_with(char::is_whitespace)) && go_build.replace(line).is_some() {
                    return Err(());
                }
            }
            binary_only |= line == "//go:binary-only-package";
        }
        while !line.is_empty() {
            if in_comment {
                match line.find("*/") {
                    Some(i) => {
                        in_comment = false;
                        line = line[i + 2..].trim();
                        continue;
                    }
                    None => continue 'lines,
                }
            }
            if line.starts_with("//") {
                continue 'lines;
            }
            match line.strip_prefix("/*") {
                Some(after) => {
                    in_comment = true;
                    line = after.trim();
                }
                None => break 'lines,
            }
        }
    }
    Ok((&content[..end], go_build, binary_only))
}

/// What `go` does with a Go file in each of the [`go::CONFIGS`]. It reads the head
/// of every file first and refuses the package for one it cannot read, whatever
/// its name says. Then by its name (it does not read a file whose name leaves the
/// system out), by the build constraint in front of its package line (it refuses
/// the package when it cannot read it), by its package (it leaves out one of the
/// package `documentation`), by `//go:binary-only-package` (it no longer builds
/// those), and by whether it uses cgo: with cgo off it only reads its package
/// name, in a test it refuses it, and it refuses `#cgo` lines it cannot read. A
/// file that embeds files may not be built: `go` refuses a pattern that matches
/// none, and those are not read here.
fn built_states(path: &str, src: &str, head: &Head, own: Option<&str>, uses_cgo: bool) -> [Built; CONFIGS] {
    let is_test = path.ends_with("_test.go");
    match head.verdict {
        Verdict::Refused => return [Built::Broken; CONFIGS],
        Verdict::Unknown => return [Built::Unknown; CONFIGS],
        Verdict::Fine => {}
    }
    let Ok((header, go_build, binary_only)) = file_header(src) else {
        return [Built::Broken; CONFIGS];
    };
    // `Err` when `go` refuses the file.
    let constraint: Result<Option<Constraint>, ()> = match go_build {
        Some(line) => Constraint::parse(line).map(Some).ok_or(()),
        None => {
            let lines = header.split('\n').map(str::trim);
            let plus = lines.filter(|line| line.starts_with("//") && line.contains("+build"));
            Ok(plus
                .filter_map(Constraint::plus_build)
                .reduce(|a, b| Constraint::And(Box::new(a), Box::new(b))))
        }
    };
    std::array::from_fn(|at| {
        let (platform, cgo) = go::config(at);
        if !name_fits(path, platform) {
            return Built::No;
        }
        let Ok(constraint) = &constraint else {
            return Built::Broken;
        };
        let holds = constraint.as_ref().map_or(Some(true), |c| c.holds(platform, cgo));
        // `go` marks a package binary-only before it looks at the package of the
        // file where it reads the file whole, and only for no test where it reads
        // its index: either refuses it.
        match holds {
            Some(false) => return Built::No,
            None if binary_only => return Built::Unknown,
            Some(true) if binary_only => return Built::Broken,
            _ if own == Some("documentation") => return Built::No,
            None => return Built::Unknown,
            Some(true) => {}
        }
        if own.is_none() || (uses_cgo && is_test) {
            return Built::Broken;
        }
        if uses_cgo {
            let condition = |text: &str| auto_holds(text, platform, cgo);
            match go_head::cgo_lines(&head.cgo_lines, condition, cgo) {
                Verdict::Refused => return Built::Broken,
                Verdict::Unknown => return Built::Unknown,
                Verdict::Fine if !cgo => return Built::NameOnly,
                Verdict::Fine => {}
            }
        }
        match (head.embeds && !is_test, uses_cgo) {
            (true, _) => Built::Unknown,
            (false, true) => Built::Cgo,
            (false, false) => Built::Yes,
        }
    })
}

/// Whether a word in front of the verb of a `#cgo` line holds (`matchAuto`): one
/// with `&`, `|` or a bracket is an expression of `//go:build`, any other one of
/// `// +build`. One that `go` cannot read does not hold.
fn auto_holds(text: &str, platform: (&str, &str), cgo: bool) -> Option<bool> {
    let constraint = match text.contains(['&', '|', '(', ')']) {
        true => Constraint::parse(&format!("//go:build {text}")),
        false => Constraint::plus_build(&format!("// +build {text}")),
    };
    constraint.map_or(Some(false), |c| c.holds(platform, cgo))
}

/// A string of Go in double quotes at the start of `said`, read as
/// `strconv.Unquote` reads it, and the byte behind it. None when it is none, or
/// when it has an escape that is not read here.
fn quoted(said: &str) -> Option<(String, usize)> {
    let mut out = String::new();
    let mut chars = said.char_indices().skip(1).peekable();
    while let Some((at, c)) = chars.next() {
        let c = match c {
            '"' => return Some((out, at + 1)),
            '\n' => return None,
            '\\' => {
                let (_, escaped) = chars.next()?;
                let mut number = |digits: usize, radix: u32| {
                    let text: String = (0..digits).filter_map(|_| chars.next().map(|(_, c)| c)).collect();
                    (text.len() == digits)
                        .then(|| u32::from_str_radix(&text, radix).ok())
                        .flatten()
                };
                match escaped {
                    '"' | '\\' => escaped,
                    'n' => '\n',
                    't' => '\t',
                    'r' => '\r',
                    'a' => '\u{7}',
                    'b' => '\u{8}',
                    'f' => '\u{c}',
                    'v' => '\u{b}',
                    // One byte: only one of ASCII is a character by itself.
                    'x' => char::from_u32(number(2, 16).filter(|b| *b < 0x80)?)?,
                    'u' => char::from_u32(number(4, 16)?)?,
                    'U' => char::from_u32(number(8, 16)?)?,
                    '0'..='7' => {
                        let rest = number(2, 8)?;
                        char::from_u32((escaped as u32 - '0' as u32) * 64 + rest).filter(char::is_ascii)?
                    }
                    _ => return None,
                }
            }
            c => c,
        };
        out.push(c);
    }
    None
}

/// True for a character that `go` reads as part of a word. A space of another kind,
/// a character that is not printed, and a sign that stands alone are none.
fn in_word(c: char) -> bool {
    match c.is_ascii() {
        true => c.is_ascii_graphic() && !matches!(c, '(' | ')' | '[' | ']' | '{' | '}' | ','),
        // `go` takes a character that it can print. Of those beyond ASCII, a
        // letter or a digit is taken for sure; of any other, which `go` may not
        // print (a mark of format, one that is not assigned yet), nothing is sure.
        false => c.is_alphanumeric(),
    }
}

/// The words of a line of a `go.mod` or a `go.work` as `go` splits them, each as
/// it is written: a string in quotes is one word with its quotes, each of
/// `( ) [ ] { } ,` is one, and `//` starts a comment. `=>` is a word only when it
/// stands alone: `a=>b` is one word. None when `go` refuses the line: a character
/// it does not read, a string that does not end, or a comment of the form `/*`.
fn tokens(line: &str) -> Option<Vec<&str>> {
    let mut found = Vec::new();
    let mut rest = line;
    loop {
        rest = rest.trim_start_matches([' ', '\t', '\r']);
        if rest.is_empty() || rest.starts_with("//") {
            return Some(found);
        }
        if rest.starts_with("/*") {
            return None;
        }
        let first = rest.chars().next()?;
        let end = match first {
            '(' | ')' | '[' | ']' | '{' | '}' | ',' => 1,
            '"' | '`' => {
                let mut chars = rest.char_indices().skip(1);
                loop {
                    let (at, c) = chars.next()?;
                    if c == first {
                        break at + 1;
                    }
                    if c == '\\' && first == '"' {
                        chars.next()?;
                    }
                }
            }
            c if in_word(c) => {
                let mut end = 0;
                for (at, c) in rest.char_indices() {
                    if !in_word(c) || rest[at..].starts_with("//") {
                        break;
                    }
                    if rest[at..].starts_with("/*") {
                        return None;
                    }
                    end = at + c.len_utf8();
                }
                end
            }
            _ => return None,
        };
        found.push(&rest[..end]);
        rest = &rest[end..];
    }
}

/// What a word says, as `go` reads it: a string in double quotes without them.
/// None for one that `go` refuses: a quote of another kind, or one inside a word.
fn unquote(word: &str) -> Option<String> {
    if word.starts_with('"') {
        let (said, end) = quoted(word)?;
        return (end == word.len()).then_some(said);
    }
    (!word.contains(['"', '\'', '`'])).then(|| word.to_string())
}

/// What a `go.mod` or a `go.work` says: lines, and blocks with the words in front
/// of their `(` and their lines.
enum Statement<'t> {
    Line(Vec<&'t str>),
    Block(Vec<&'t str>, Vec<Vec<&'t str>>),
}

/// The statements of a `go.mod` or a `go.work`, as `go` finds them. Lines end at
/// `\n` only: a `\r` is a space. A block opens with a `(` that ends a line behind
/// its first word, and `( )` there is an empty one; a `(` anywhere else is a word
/// of its line. None when `go` refuses the file: a line it cannot split, a block
/// that does not end, or a `)` with more behind it.
fn statements(text: &str) -> Option<Vec<Statement<'_>>> {
    let mut found = Vec::new();
    let mut lines = text.split('\n');
    while let Some(line) = lines.next() {
        let words = tokens(line)?;
        match &words[..] {
            [] => {}
            [head @ .., "(", ")"] if !head.is_empty() => found.push(Statement::Block(head.to_vec(), Vec::new())),
            [head @ .., "("] if !head.is_empty() => {
                let mut inside = Vec::new();
                loop {
                    let words = tokens(lines.next()?)?;
                    match words.first() {
                        None => {}
                        Some(&")") if words.len() == 1 => break,
                        Some(&")") => return None,
                        Some(_) => inside.push(words),
                    }
                }
                found.push(Statement::Block(head.to_vec(), inside));
            }
            _ => found.push(Statement::Line(words)),
        }
    }
    Some(found)
}

/// True for a folder written as an absolute path, which is not in the repository.
fn is_absolute(folder: &str) -> bool {
    let drive = folder.as_bytes();
    folder.starts_with(['/', '\\']) || (drive.len() >= 2 && drive[0].is_ascii_alphabetic() && drive[1] == b':')
}

/// True for what `go` takes as a folder on the right of a `replace` line.
fn is_folder(written: &str) -> bool {
    let relative = ["./", "../", ".\\", "..\\"]
        .iter()
        .any(|start| written.starts_with(start));
    relative || written == "." || written == ".." || is_absolute(written)
}

/// A version on a line, as `go` writes it. `strict` for a line that `go` reads of
/// the module it runs in, where it takes no other way of writing one.
fn version_of(word: &str, strict: bool) -> Option<String> {
    let written = unquote(word)?;
    let canonical = go::canonical_version(&written)?;
    (!strict || canonical == written).then_some(canonical)
}

/// True for a version of a `gopkg.in` path in the old `-gopkgin-` form: in the
/// `go.mod` of a module that it runs in, `go` reads only what follows that
/// (`fixVersion`), elsewhere the version as written. Such a line is refused here
/// as one of a module that `go` runs in.
fn gopkgin(path: &str, version: &str) -> bool {
    path.starts_with("gopkg.in/") && version.contains("-gopkgin-")
}

/// A `replace` line as `go` reads it: the path it replaces, as `path@version` when
/// it is for one version, and what stands on the right, a folder or
/// `path@version`.
fn replacement(args: &[&str], strict: bool) -> Option<(String, String)> {
    let arrow = if args.get(1) == Some(&"=>") { 1 } else { 2 };
    if args.len() < arrow + 2 || args.len() > arrow + 3 || args[arrow] != "=>" {
        return None;
    }
    let old = unquote(args[0])?;
    let (_, major) = go::split_path_version(&old)?;
    let old = match arrow {
        2 => {
            let version = version_of(args[1], strict)?;
            if !go::fits_major(&version, major) || (strict && gopkgin(&old, &version)) {
                return None;
            }
            format!("{old}@{version}")
        }
        _ => old,
    };
    let new = unquote(args[arrow + 1])?;
    let new = match args.get(arrow + 2) {
        // `go` here runs on no Windows: a `\` would be part of a name.
        None if is_folder(&new) && !new.contains('\\') => new,
        None => return None,
        Some(_) if is_folder(&new) => return None,
        Some(version) => {
            let version = version_of(version, strict)?;
            // Of a module that it runs in, `go` checks the module on the right as one
            // it requires.
            if strict && (!go::fits_path(&new, &version) || gopkgin(&new, &version)) {
                return None;
            }
            format!("{new}@{version}")
        }
    };
    Some((old, new))
}

/// The sites of a `go.mod` or `go.work` that `go` cannot read at all: one written
/// in UTF-16, as `go` reads the bytes as UTF-8.
pub(crate) fn unreadable(path: &str) -> Vec<ImportSite> {
    vec![site(path, "", UNREAD, "")]
}

/// What `go` refuses of a `godebug` line. It wants one word `key=value`; of a
/// `go.mod` without a `go.work`, and of a `go.work`, also a setting that it knows
/// with no value that it removed, or `default=goVERSION` of a version no newer than
/// the Go the list is from.
fn godebug(args: &[&str], is_work: bool) -> Refused {
    let checked = if is_work { Refused::Always } else { Refused::Alone };
    let [said] = args else {
        return checked.max(Refused::AsMain);
    };
    let Some((key, value)) = said.split_once('=').filter(|_| !said.contains(['"', '`', '\'', ','])) else {
        return checked.max(Refused::AsMain);
    };
    let fits = match key {
        "default" => value
            .strip_prefix("go")
            .is_some_and(|v| go::is_comparable_go(v) && go::compare_go(v, go::LISTED_GO).is_le()),
        _ => go::godebug_fits(key, value),
    };
    match fits {
        true => Refused::No,
        false => checked,
    }
}

/// True for the word of a `toolchain` line that `go` takes.
fn toolchain(args: &[&str]) -> bool {
    matches!(args, [name] if *name == "default" || *name == "go1" || name.starts_with("go1."))
}

/// True for a `toolchain` line that `go` drops of a `go.mod` when it writes the
/// file: one that names the version of the `go` line, or no version from 1.21 on.
/// Without a `go.work`, `go` refuses to run in a module whose file it would change.
fn drops_toolchain(name: &str, go_line: Option<&str>) -> bool {
    let version = name
        .strip_prefix("go")
        .filter(|_| !name.contains(['/', '\\']))
        .map(|v| v.split([' ', '\t', '-']).next().unwrap_or(v))
        .filter(|v| go::is_comparable_go(v));
    let old = version.is_none_or(|v| go::compare_go(v, "1.21").is_lt());
    old || go_line.is_some_and(|go| name.strip_prefix("go") == Some(go))
}

/// The version of a `go` line as `go` reads it in a module that another requires:
/// there it also takes `1.22.x` or `v1.22` as `1.22`.
fn lax_go(said: &str) -> Option<String> {
    if go::is_go_version(said) {
        return Some(said.to_string());
    }
    let said = said.strip_prefix('v').unwrap_or(said);
    let digits = |s: &str| s.bytes().take_while(u8::is_ascii_digit).count();
    let major = digits(said);
    let rest = said[major..].strip_prefix('.')?;
    let minor = digits(rest);
    let fine = major > 0 && !said.starts_with('0') && minor > 0 && !(rest.starts_with('0') && minor > 1);
    let behind = rest[minor..].chars().next()?;
    (fine && !behind.is_ascii_digit()).then(|| said[..major + 1 + minor].to_string())
}

/// How much of a file `go` refuses for one line.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Refused {
    No,
    /// Only when the module is the one `go` runs in, without a `go.work`.
    Alone,
    /// Only when the module is one that `go` runs in.
    AsMain,
    Always,
}

/// What `go.mod` says: the path of the module, the version of Go, what it requires,
/// excludes and takes from elsewhere. Of a `go.work`: the version of Go, the
/// folders of its modules in their order, and what it takes from elsewhere. And
/// whether `go` refuses something, as `unread`.
pub(crate) fn module_sites(path: &str, text: &str) -> Vec<ImportSite> {
    let is_work = path
        .rsplit(['/', '\\'])
        .next()
        .is_some_and(|name| name.eq_ignore_ascii_case("go.work"));
    let Some(statements) = statements(text) else {
        return vec![site(path, "", UNREAD, "")];
    };
    let mut refused = Refused::No;
    let mut lines: Vec<(&str, &[&str])> = Vec::new();
    for statement in &statements {
        match statement {
            Statement::Line(words) => lines.push((words[0], &words[1..])),
            Statement::Block(head, inside) => {
                let known: &[&str] = match is_work {
                    true => &["use", "replace", "godebug"],
                    false => &[
                        "module", "godebug", "require", "exclude", "replace", "retract", "tool", "ignore",
                    ],
                };
                match head[..] {
                    [verb] if known.contains(&verb) => lines.extend(inside.iter().map(|words| (verb, &words[..]))),
                    // Of a module that another requires, `go` skips such a block.
                    _ => refused = refused.max(Refused::AsMain),
                }
            }
        }
    }
    let mut found = Vec::new();
    let mut seen: Vec<&str> = Vec::new();
    let mut uses = 0;
    let (mut go_line, mut toolchain_line) = (None, None);
    let (mut own_path, mut retracted): (Option<String>, Vec<String>) = (None, Vec::new());
    for (verb, args) in lines {
        // `go` takes the first word as it is written, quotes and all.
        let again = seen.contains(&verb);
        seen.push(verb);
        let said = match (verb, args) {
            ("module", _) if !is_work => match (again, args) {
                (false, [one]) => match unquote(one) {
                    Some(module) => {
                        found.push(site(path, &module, MODULE, ""));
                        own_path = Some(module.clone());
                        // `go` checks the path only of a module that it runs in.
                        match go::is_main_module_path(&module) {
                            true => Refused::No,
                            false => Refused::AsMain,
                        }
                    }
                    None => Refused::Always,
                },
                _ => Refused::Always,
            },
            ("go", _) if again => Refused::Always,
            ("go", [version]) if go::is_go_version(version) => {
                found.push(site(path, version, GO, ""));
                go_line = Some(*version);
                // `1.22.0rc1`: a version that `go` reads but cannot compare. Alone in
                // such a module, the version that `go` works out is another one.
                match is_work || go::is_comparable_go(version) {
                    true => Refused::No,
                    false => Refused::Alone,
                }
            }
            ("go", [version]) if !is_work => match lax_go(version) {
                Some(version) => {
                    found.push(site(path, &version, GO, ""));
                    Refused::AsMain
                }
                None => Refused::Always,
            },
            // `go` checks the path and the version of a requirement also of a
            // module that another requires; only the way the version is written
            // just of one it runs in.
            ("require", [module, version]) if !is_work => match (unquote(module), version_of(version, false)) {
                (Some(module), Some(canonical)) if go::fits_path(&module, &canonical) => {
                    found.push(site(path, &module, REQUIRE, &canonical));
                    // `go` and `toolchain` stand for Go itself: alone, `go` would write
                    // such a line as a `go` or `toolchain` line.
                    let toolchain = matches!(module.as_str(), "go" | "toolchain");
                    match version_of(version, true) {
                        Some(_) if gopkgin(&module, &canonical) => Refused::AsMain,
                        Some(_) if toolchain => Refused::Alone,
                        Some(_) => Refused::No,
                        None => Refused::AsMain,
                    }
                }
                _ => Refused::Always,
            },
            // Of a module that another requires, `go` skips a `retract` line that it
            // cannot read.
            ("retract", [version]) if !is_work => match version_of(version, true) {
                Some(version) => {
                    retracted.push(version);
                    Refused::No
                }
                None => Refused::AsMain,
            },
            ("retract", ["[", low, ",", high, "]"]) if !is_work => {
                match (version_of(low, true), version_of(high, true)) {
                    (Some(low), Some(high)) => {
                        retracted.extend([low, high]);
                        Refused::No
                    }
                    _ => Refused::AsMain,
                }
            }
            ("retract", _) if !is_work => Refused::AsMain,
            ("ignore", [folder]) if !is_work && unquote(folder).is_some() => Refused::No,
            ("toolchain", [name]) if !again && toolchain(args) => {
                toolchain_line = Some(*name);
                Refused::No
            }
            ("godebug", _) => godebug(args, is_work),
            ("exclude", [module, version]) if !is_work => match (unquote(module), version_of(version, true)) {
                (Some(module), Some(version)) if go::fits_path(&module, &version) => {
                    found.push(site(path, &format!("{module}@{version}"), EXCLUDE, ""));
                    match gopkgin(&module, &version) {
                        true => Refused::AsMain,
                        false => Refused::No,
                    }
                }
                _ => Refused::AsMain,
            },
            ("replace", _) => match replacement(args, !is_work) {
                Some((old, new)) => {
                    found.push(site(path, &old, REPLACE, &new));
                    Refused::No
                }
                None => Refused::AsMain,
            },
            ("tool", [package]) if !is_work => match unquote(package) {
                // `go` checks the path of a tool of a module that it runs in.
                Some(package) if go::is_import_path_syntax(&package) => Refused::No,
                _ => Refused::AsMain,
            },
            ("use", [folder]) if is_work => match unquote(folder) {
                Some(folder) => {
                    found.push(site(path, &uses.to_string(), USE, &folder));
                    uses += 1;
                    Refused::No
                }
                None => Refused::Always,
            },
            // What `go` reads even of a module that another requires.
            ("module" | "go" | "require" | "ignore", _) => Refused::Always,
            // Unknown, or read only of the module that `go` runs in.
            _ => Refused::AsMain,
        };
        refused = refused.max(said);
    }
    // `go` runs in no module without a path.
    if !is_work && !seen.contains(&"module") {
        refused = refused.max(Refused::AsMain);
    }
    // A retracted version has to fit the path of the module, as a required one does.
    let fits_own = |v: &String| {
        own_path
            .as_deref()
            .is_some_and(|own| go::fits_path(own, v) && !gopkgin(own, v))
    };
    if !retracted.iter().all(fits_own) {
        refused = refused.max(Refused::AsMain);
    }
    if !is_work && toolchain_line.is_some_and(|name| drops_toolchain(name, go_line)) {
        refused = refused.max(Refused::Alone);
    }
    match refused {
        Refused::No => {}
        Refused::Alone if !is_work => found.push(site(path, "", UNREAD, ALONE)),
        Refused::AsMain if !is_work => found.push(site(path, "", UNREAD, AS_MAIN)),
        _ => found.push(site(path, "", UNREAD, "")),
    }
    found
}

/// Where a file uses the packages it imports.
#[derive(Default)]
pub(crate) struct PackageUses<'s> {
    /// The byte at which the code behind the imports starts.
    pub code: usize,
    /// The byte of each name that stands before a dot, and the name.
    pub at: Vec<(usize, &'s str)>,
}

impl<'s> PackageUses<'s> {
    /// Every word before a dot that is one of `names`. Whether a variable hides the
    /// package there is for the scopes to say.
    pub fn of(src: &'s str, code: usize, names: &[&str]) -> PackageUses<'s> {
        let mut found = Vec::new();
        let in_word = |c: char| c.is_alphanumeric() || c == '_';
        for (dot, _) in src[code..].match_indices('.') {
            let before = src[code..code + dot].trim_end();
            let word = before.rsplit(|c| !in_word(c)).next().unwrap_or("");
            let start = code + before.len() - word.len();
            let is_member = src[code..start].trim_end().ends_with('.');
            if names.contains(&word) && !is_member {
                found.push((start, word));
            }
        }
        PackageUses { code, at: found }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(sites: Vec<ImportSite>) -> Vec<(String, String, String)> {
        sites.into_iter().map(|s| (s.module, s.name, s.alias)).collect()
    }

    #[test]
    fn every_way_to_import_is_read_and_nothing_below() {
        let src = "// Copyright\n/* import \"no\" */\n//go:build linux\n\npackage cart // the cart\n\nimport \"fmt\"\n\
                   import (\n\tm \"example.com/shop/money\"\n\t. \"example.com/shop/tax\" // rates\n\t_ \"example.com/shop/seed\"\n\
                   \t\"example.com/shop/v2\"; \"gopkg.in/yaml.v3\"\n\t`example.com/raw`\n)\n\n\
                   var names = []string{\n\t\"example.com/no\",\n}\n\nfunc f() { import_(\"no\") }\n";
        let (sites, code) = imports("cart/cart.go", src, src.as_bytes());
        // `//go:build linux`: built on Linux only.
        let want = [
            ("cart", "package", "built 110000 110000"),
            ("fmt", "", "fmt"),
            ("example.com/shop/money", "*", "m"),
            ("example.com/shop/tax", "*", "."),
            ("example.com/shop/seed", "*", "_"),
            ("example.com/shop/v2", "", "shop"),
            ("gopkg.in/yaml.v3", "", "yaml"),
            ("example.com/raw", "", "raw"),
        ];
        assert_eq!(
            read(sites),
            want.map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
        );
        assert!(src[code..].trim_start().starts_with("var names"));
        for broken in [
            "",
            "package",
            "package a\nimport",
            "package a\nimport (\"x",
            "\u{feff}package a",
        ] {
            imports("a.go", broken, broken.as_bytes());
        }
    }

    #[test]
    fn a_file_says_on_which_systems_go_builds_it() {
        let on = |path: &str, src: &str| imports(path, src, src.as_bytes()).0[0].alias.clone();
        let lines = |head: &str| format!("{head}\n\npackage a\n");
        let tag = |expression: &str| on("a/a.go", &lines(&format!("//go:build {expression}")));
        let plus = |terms: &str| on("a/a.go", &lines(&format!("// +build {terms}")));
        assert_eq!(on("a/a.go", "package a\n"), "_");
        assert_eq!(
            on("a/gen.go", "//go:build ignore\n\npackage main\n"),
            "built 000000 000000"
        );
        assert_eq!(
            on("a/a.go", "// Copyright\n\n//go:build linux || darwin\n\npackage a\n"),
            "built 111100 111100"
        );
        assert_eq!(on("a/a_windows.go", "package a\n"), "built 000011 000011");
        assert_eq!(on("a/a_linux_arm64_test.go", "package a\n"), "built 010000 010000");
        assert_eq!(on("a/linux.go", "package a\n"), "_");
        assert_eq!(tag("!windows && (amd64 || arm64)"), "built 111100 111100");
        assert_eq!(tag("unix"), "built 111100 111100");
        // With cgo on, then off.
        assert_eq!(tag("cgo"), "built 111111 000000");
        assert_eq!(
            on("a/a.go", "//go:build cgo\n\npackage a\n\nimport \"C\"\n"),
            "built cccccc 000000"
        );
        assert_eq!(tag("!cgo"), "built 000000 111111");
        assert_eq!(tag("go1.21 && !go1.99"), "_");
        assert_eq!(tag("integration"), "built 000000 000000");
        // A tag beyond ASCII: `go` takes letters and digits of Unicode, which this
        // does not know (`²` and `Ⅻ` are no such for `go`). Nor a `goexperiment`.
        for beyond in ["!été", "!x²", "!Ⅻ", "linux && !é"] {
            assert_eq!(tag(beyond), "built uuuuuu uuuuuu", "{beyond}");
        }
        assert_eq!(plus("!x²"), "_");
        assert_eq!(tag("goexperiment.greenteagc"), "built uuuuuu uuuuuu");
        assert_eq!(tag("linux && goexperiment.x"), "built uu0000 uu0000");
        // An expression that `go` cannot read, or two of them: `go` refuses the
        // package, wherever the name of the file lets it read the file.
        for bad in [
            "linux &&",
            "!!!ignore",
            "linux\u{b}||\u{b}!linux",
            "(linux",
            "linux)",
            "a | b",
            "",
        ] {
            assert_eq!(tag(bad), "built xxxxxx xxxxxx", "{bad:?}");
        }
        assert_eq!(
            on("a/a_windows.go", "//go:build linux &&\n\npackage a\n"),
            "built 0000xx 0000xx"
        );
        assert_eq!(
            on("a/a.go", "//go:build linux\n//go:build darwin\n\npackage a\n"),
            "built xxxxxx xxxxxx"
        );
        let terms: Vec<String> = (0..1001).map(|i| format!("t{i}")).collect();
        assert_eq!(tag(&terms.join(" || ")), "built xxxxxx xxxxxx");
        assert_eq!(tag(&terms[..1000].join(" || ")), "built 000000 000000");
        // After `//go:build`, any space will do.
        assert_eq!(
            on("a/a.go", "//go:build\u{b}linux\n\npackage a\n"),
            "built 110000 110000"
        );
        // The old lines, as `go` reads them.
        assert_eq!(plus("linux,amd64 darwin"), "built 101100 101100");
        for never in ["", "!!linux", "!", "bad-tag", "linux,"] {
            assert_eq!(plus(never), "built 000000 000000", "{never:?}");
        }
        assert_eq!(plus("!bad-tag"), "_");
        let many = (0..101).map(|i| format!("t{i}")).collect::<Vec<_>>().join(",");
        assert_eq!(plus(&format!("ignore,{many}")), "_");
        assert_eq!(
            on("a/a.go", "// +build linux\n// +build amd64\n\npackage a\n"),
            "built 100000 100000"
        );
        // Without a blank line behind it a `+build` line counts for nothing, nor behind
        // a `/* */` comment; in such a comment or behind the package line neither
        // does a `//go:build` one.
        assert_eq!(on("a/a.go", "// +build ignore\npackage a\n"), "_");
        assert_eq!(on("a/a.go", "/* note */\n\n// +build ignore\n\npackage a\n"), "_");
        assert_eq!(on("a/a.go", "/*\n//go:build ignore\n*/\n\npackage a\n"), "_");
        assert_eq!(on("a/a.go", "package a\n\n//go:build ignore\n"), "_");
        // `go` takes a mark of the byte order in front away.
        assert_eq!(
            on("a/a.go", "\u{feff}//go:build ignore\n\npackage a\n"),
            "built 000000 000000"
        );
        // A file without a package line `go` refuses: its index reads the head of
        // every file before it looks at the name or the constraint.
        assert_eq!(on("a/a.go", "// helper\nfunc Close() {}\n"), "built xxxxxx xxxxxx");
        for head in [
            "//go:build ignore\n\nfunc Close() {}\n",
            "package a\n\nimport \"a b\"\n",
            ";package a\n",
            "package a\n// \u{feff}\nimport \"x\"\n",
            "//go:build linux\n//go:build linux\n\npackage a\n",
        ] {
            assert_eq!(on("a/a_windows.go", head), "built xxxxxx xxxxxx", "{head:?}");
        }
        let broken = b"package a\n// \xff\n";
        let text = String::from_utf8_lossy(broken);
        assert_eq!(imports("a/a.go", &text, broken).0[0].alias, "built xxxxxx xxxxxx");
        // Binary-only: `go` no longer builds such a package. Of the package
        // `documentation` it leaves a file out before it looks for cgo.
        let binary = "//go:binary-only-package\n\npackage a\n";
        assert_eq!(on("a/a.go", binary), "built xxxxxx xxxxxx");
        assert_eq!(on("a/a_test.go", binary), "built xxxxxx xxxxxx");
        assert_eq!(
            on("a/a_test.go", "package documentation\n\nimport \"C\"\n"),
            "built 000000 000000"
        );
        // `#cgo` lines: `go` refuses those it cannot read, with cgo on or off, where
        // they count; it checks their flags only where cgo builds.
        let cgo = |lines: &str| on("a/a.go", &format!("package a\n\n{lines}\nimport \"C\"\n"));
        assert_eq!(cgo("// #cgo LDFLAGS: -lm"), "built cccccc nnnnnn");
        assert_eq!(cgo("// #cgo BADVERB: x"), "built xxxxxx xxxxxx");
        assert_eq!(cgo("// #cgo CFLAGS -O2"), "built xxxxxx xxxxxx");
        assert_eq!(cgo("// #cgo linux BADVERB: x"), "built xxcccc xxnnnn");
        assert_eq!(cgo("// #cgo CFLAGS: -fplugin=x.so"), "built uuuuuu nnnnnn");
        assert_eq!(cgo("// #cgo LDFLAGS: -L${SRCDIR}/lib"), "built uuuuuu uuuuuu");
        assert_eq!(cgo("// #cgo goexperiment.x LDFLAGS: -lm"), "built cccccc nnnnnn");
        // A file that embeds files: `go` refuses a pattern that matches none.
        let embed = "package a\n\nimport _ \"embed\"\n\n//go:embed x.txt\nvar x string\n";
        assert_eq!(on("a/a.go", embed), "built uuuuuu uuuuuu");
        assert_eq!(on("a/a_test.go", embed), "_");
        assert_eq!(
            imports("a/a.go", "func Close() {}\n", b"func Close() {}\n").0[0].module,
            ""
        );
        // cgo: with cgo off only the package name counts; in a test `go` refuses it.
        assert_eq!(on("a/a.go", "package a\n\nimport \"C\"\n"), "built cccccc nnnnnn");
        assert_eq!(on("a/a_test.go", "package a\n\nimport \"C\"\n"), "built xxxxxx xxxxxx");
    }

    #[test]
    fn a_commented_import_is_none_and_a_version_is_no_name() {
        let text = "package web\n\nimport \"fmt\"\nimport (\n\t\"shop/store\"\n\t// \"shop/old\"\n\tdb \"shop/database\"\n\t. \"shop/dsl\"\n\t_ \"shop/driver\"\n\t\"gopkg.in/yaml.v3\"\n\t\"github.com/a/router/v5\"\n)\n\nvar a = \"import\"\n";
        let want = [
            ("web", "package", "_"),
            ("fmt", "", "fmt"),
            ("shop/store", "", "store"),
            ("shop/database", "*", "db"),
            ("shop/dsl", "*", "."),
            ("shop/driver", "*", "_"),
            ("gopkg.in/yaml.v3", "", "yaml"),
            ("github.com/a/router/v5", "", "router"),
        ];
        assert_eq!(
            read(imports("web/web.go", text, text.as_bytes()).0),
            want.map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
        );
    }

    #[test]
    fn a_go_mod_gives_its_path_and_its_replacements() {
        let text = "// the shop\nmodule example.com/shop // v1\n\ngo 1.22\n\nrequire (\n\texample.com/a v1.0.0\n)\n\n\
                    replace example.com/tax => ../tax\nreplace (\n\t\"example.com/b\" v1.2.0 => ./third/b\n\
                    \texample.com/c => example.com/fork v0.1.0\n)\n";
        let want = [
            ("example.com/shop", "module", ""),
            ("1.22", "go", ""),
            ("example.com/a", "require", "v1.0.0"),
            ("example.com/tax", "replace", "../tax"),
            ("example.com/b@v1.2.0", "replace", "./third/b"),
            ("example.com/c", "replace", "example.com/fork@v0.1.0"),
        ];
        assert_eq!(read(module_sites("go.mod", text)), triples(&want));
    }

    fn triples(want: &[(&str, &str, &str)]) -> Vec<(String, String, String)> {
        want.iter()
            .map(|(a, b, c)| (a.to_string(), b.to_string(), c.to_string()))
            .collect()
    }

    #[test]
    fn a_go_work_gives_its_folders_and_its_replacements() {
        let text = "go 1.22\n\ntoolchain go1.22.1\ngodebug (\n\tpanicnil=1\n)\n\nuse ./app // the server\nuse (\n\t./lib\n\
                    \t\"./has space\"\n\t\"./my\\x20lib\"\n\tother\n\t/abs/elsewhere\n\t// ./commented\n)\nuse(\n\t./tight\n)\n\n\
                    replace example.com/tax => ../tax\nreplace (\n\texample.com/c => example.com/fork v0.1.0\n\
                    \texample.com/d v1.0.0 => ./d\n)\n";
        let want = [
            ("1.22", "go", ""),
            ("0", "use", "./app"),
            ("1", "use", "./lib"),
            ("2", "use", "./has space"),
            ("3", "use", "./my lib"),
            ("4", "use", "other"),
            ("5", "use", "/abs/elsewhere"),
            ("6", "use", "./tight"),
            ("example.com/tax", "replace", "../tax"),
            ("example.com/c", "replace", "example.com/fork@v0.1.0"),
            ("example.com/d@v1.0.0", "replace", "./d"),
        ];
        assert_eq!(read(module_sites("go.work", text)), triples(&want));
        // `use` belongs to a `go.work` only, and `module` and `require` to a `go.mod`.
        assert_eq!(
            read(module_sites("a/go.mod", "module m\nuse ./x\n")),
            triples(&[("m", "module", ""), ("", "unread", "main")])
        );
    }

    #[test]
    fn a_go_work_that_go_refuses_says_so() {
        for text in [
            "\u{feff}go 1.22\nuse ./app\n",
            "use `./app`\n",
            "module example.com/not\nuse ./app\n",
            "require example.com/x v1.0.0\nuse ./app\n",
            "use ./app\nreplace example.com/x => third/x\n",
            "use \"./app\n",
            "use \"./a\\q\"\n",
            "use \"./a\\'b\"\n",
            // An arrow that does not stand alone is part of a word.
            "use ./app\nreplace example.com/x=>./x\n",
            "use ./app\nreplace example.com/x => ./x v1.0.0\n",
            "go 1.22\ngo 1.23\nuse ./app\n",
            "go 1.22.x\nuse ./app\n",
            "go (\n\t1.22\n)\nuse ./app\n",
            "toolchain go1.22.1\ntoolchain go1.22.2\nuse ./app\n",
            "toolchain 1.22.1\nuse ./app\n",
            "godebug nosuchsetting=1\nuse ./app\n",
            "godebug default=go1.99\nuse ./app\n",
            "godebug asynctimerchan=1\nuse ./app\n",
            "use (\n\t./app\n",
            "use (\n\t./app\n) ./lib\n",
            "use ./app /* old */\n",
            "use ./app\nreplace example.com/x/v1 => ./x\n",
            "use ./app\nreplace example.com/x v2.0.0 => ./x\n",
            "use ./app\nexclude example.com/x v1.0.0\n",
            "use ./app\nfrob (\n)\n",
            "use ./app\u{a0}\n",
        ] {
            let sites = read(module_sites("go.work", text));
            assert!(
                sites.contains(&("".into(), "unread".into(), "".into())),
                "{text:?}: {sites:?}"
            );
        }
        for fine in [
            "go 1.23\ntoolchain go1.23.0\nuse ./app\n",
            "go 1.23\r\nuse ./app\r\nreplace ()\r\n",
            "use ./app\ngodebug default=go1.21\n",
            "use ./app\nreplace example.com/x v1.2 => ./x\n",
            // `go` takes these in a `go.work` that it drops of a `go.mod`.
            "go 1.22\ntoolchain default\nuse ./app\n",
            "go 1.22.0\ntoolchain go1.22.0\nuse ./café\n",
        ] {
            let sites = read(module_sites("go.work", fine));
            assert!(
                !sites.iter().any(|(_, name, _)| name == "unread"),
                "{fine:?}: {sites:?}"
            );
        }
    }

    #[test]
    fn a_go_mod_gives_its_version_and_what_it_requires() {
        let text = "module example.com/shop\n\ngo 1.22.1\n\nrequire example.com/a v1.0.0\nrequire (\n\
                    \texample.com/b v1.2.0 // indirect\n\t\"example.com/c\" v0.1.0\n)\nexclude example.com/a v0.9.0\n";
        let want = [
            ("example.com/shop", "module", ""),
            ("1.22.1", "go", ""),
            ("example.com/a", "require", "v1.0.0"),
            ("example.com/b", "require", "v1.2.0"),
            ("example.com/c", "require", "v0.1.0"),
            ("example.com/a@v0.9.0", "exclude", ""),
        ];
        assert_eq!(read(module_sites("go.mod", text)), triples(&want));
    }

    /// What `go` refuses of a `go.mod`: "" when nothing, "main" when only of the
    /// module it runs in, "all" when also of one that another requires.
    fn refused(text: &str) -> &'static str {
        let sites = read(module_sites("a/go.mod", text));
        let unread: Vec<&str> = sites.iter().filter(|s| s.1 == "unread").map(|s| s.2.as_str()).collect();
        match unread[..] {
            [] => "",
            ["alone"] => "alone",
            ["main"] => "main",
            [""] => "all",
            _ => panic!("{sites:?}"),
        }
    }

    #[test]
    fn a_go_mod_that_go_refuses_says_how_much() {
        let module = "module example.com/m\n";
        assert_eq!(refused(module), "");
        assert_eq!(
            refused(&format!("{module}go 1.22\r\nrequire example.com/a v1.0.0\r\n")),
            ""
        );
        for main in [
            "go 1.22\n",
            "frobnicate x\n",
            "toolchain 1.22.1\n",
            "require example.com/a v1.2\n",
            "replace example.com/a=>./a\n",
            "replace example.com/a/v1 => ./a\n",
            "replace example.com/a v2.0.0 => ./a\n",
            "replace gopkg.in/yaml => ./a\n",
            "exclude example.com/a v2.0.0\n",
            "retract v1.0\n",
            "retract [v1.0.0, v1.1]\n",
            "retract anything at all\n",
            "tool example.com/m/aux\n",
            "tool \"example.com/m/a b\"\n",
            "(\n)\n",
            "frob ( x (\n\trequire example.com/z v1.0.0\n)\n",
            "replace example.com/a => ./a v1.0.0\n",
            "replace example.com/a => a\n",
            "go 1.22.x\n",
            "toolchain (\n\tgo1.22.1\n)\n",
            // A retracted version fits the path of the module, as `go` checks it.
            "retract v2.0.0\n",
            "retract [v1.0.0, v2.0.0]\n",
            // The module on the right of a `replace` line, as one that it requires.
            "replace example.com/unused => example.com/fork/v2 v1.0.0\n",
            "replace example.com/unused => example.com/fork/v1 v1.0.0\n",
            "replace example.com/unused => gopkg.in/fork v1.0.0\n",
            // `go` reads a `gopkg.in` version in the `-gopkgin-` form as what follows
            // it, only of a module that it runs in.
            "require gopkg.in/foo.v1 v1.0.0-gopkgin-v2.0.0\n",
            "exclude gopkg.in/foo.v1 v1.0.0-gopkgin-v2.0.0\n",
            "replace gopkg.in/foo.v1 v1.0.0-gopkgin-v2.0.0 => ./foo\n",
            "replace example.com/unused => gopkg.in/fork.v1 v1.0.0-gopkgin-v2.0.0\n",
        ] {
            let text = if main.starts_with("go 1.22\n") {
                main.to_string()
            } else {
                format!("{module}{main}")
            };
            assert_eq!(refused(&text), "main", "{main:?}");
        }
        for all in [
            // As one that another requires, `go` reads it as written: not a `.v2`.
            "module example.com/m\nrequire gopkg.in/foo.v2 v1.0.0-gopkgin-v2.0.0\n",
            "\u{feff}module example.com/m\n",
            "module example.com/m\nmodule example.com/m\n",
            "module example.com/m\ngo 1.22\ngo 1.22\n",
            "module example.com/m\rgo 1.22\r",
            "module example.com/m\nrequire (\n\texample.com/a v1.0.0\n",
            "module example.com/m\nrequire example.com/a\n",
            "module example.com/m\nrequire example.com/a latest\n",
            "module \"example.com/m\\'\"\n",
            "module example.com/m\nrequire example.com/a v2.0.0\n",
            "module example.com/m\nrequire example.com/a/v1 v1.0.0\n",
            "module example.com/m\nrequire gopkg.in/yaml v1.0.0\n",
            "module example.com/m\u{e000}\n",
            "module example.com/m\nignore ./a\u{200b}\n",
            "module example.com/m\ngo 1\n",
        ] {
            assert_eq!(refused(all), "all", "{all:?}");
        }
        // Of the module it runs in, `go` checks the path, but not of others.
        for path in ["example.com/m~1", "toolchain", "-m", "example.com/con/m", "~m", "+m"] {
            assert_eq!(refused(&format!("module {path}\n")), "main", "{path}");
        }
        // With a `retract` line also whether it can tell the major version of it.
        assert_eq!(refused("module example.com/m/v1\n"), "");
        assert_eq!(refused("module example.com/m/v1\nretract v1.0.0\n"), "main");
        assert_eq!(refused("module example.com/m/v2\nretract v2.1.0\n"), "");
        assert_eq!(refused("module example.com/m/v2\nretract v1.5.0\n"), "main");
        assert_eq!(
            refused("module gopkg.in/app.v1\nretract v1.0.0-gopkgin-v2.0.0\n"),
            "main"
        );
        // Go itself is no module to require: alone, `go` would write such a line as
        // a `go` or `toolchain` line; in a workspace it writes nothing.
        for toolchain in ["require toolchain v1.0.0\n", "require go v1.21.0\n"] {
            assert_eq!(refused(&format!("{module}{toolchain}")), "alone", "{toolchain:?}");
        }
        for fine in [
            "require gopkg.in/yaml.v3 v3.0.1\n",
            "require example.com/a v2.0.0+incompatible\n",
            "require example.com/a/v2 v2.0.0+incompatible\n",
            "require gopkg.in/check.v1 v0.0.0-20161208181325-20d25e280405\n",
            "go 1.22.0\ntoolchain go1.22.5\n",
            "toolchain go1.21.0\n",
            "retract [v1.0.0, v1.1.0] // broken\n",
            "replace example.com/unused => example.com/fork/v2 v2.0.0\n",
            "tool example.com/m/cmd/gen\n",
            "require example.com/a v1.0.0 // café\n",
        ] {
            assert_eq!(refused(&format!("{module}{fine}")), "", "{fine:?}");
        }
        // A `(` in the middle of a line makes no block: `go` reads the lines in it.
        let lone = read(module_sites("a/go.mod", "module m\n(\ngo 1.25\n)\n"));
        assert!(lone.contains(&("1.25".into(), "go".into(), "".into())), "{lone:?}");
        let skipped = read(module_sites(
            "a/go.mod",
            "module m\nfrob ( x (\n\trequire example.com/z v1.0.0\n)\n",
        ));
        assert!(!skipped.iter().any(|s| s.1 == "require"), "{skipped:?}");
        // A version of Go that `go` reads but cannot compare, and a `toolchain` line
        // that `go` would drop: alone, `go` refuses the file it would change.
        for alone in [
            "go 1.22.0rc1\n",
            "toolchain default\n",
            "toolchain go1\n",
            "go 1.22.3\ntoolchain go1.22.3\n",
            "go 1.22\ntoolchain go1.20\n",
        ] {
            assert_eq!(refused(&format!("{module}{alone}")), "alone", "{alone:?}");
        }
        // Its `godebug` lines `go` checks only when no `go.work` is in use; how they
        // are written, also then.
        for alone in [
            "godebug nosuchsetting=1\n",
            "godebug asynctimerchan=1\n",
            "godebug default=go1.99\n",
        ] {
            assert_eq!(refused(&format!("{module}{alone}")), "alone", "{alone:?}");
        }
        assert_eq!(refused(&format!("{module}godebug asynctimerchan=0\n")), "");
        assert_eq!(refused(&format!("{module}godebug panicnil\n")), "main");
        // A version that `go` reads of a required module only, as it writes it.
        let lax = read(module_sites(
            "a/go.mod",
            "module m\ngo 1.22.x\nrequire example.com/a v1.2\n",
        ));
        assert!(lax.contains(&("1.22".into(), "go".into(), "".into())), "{lax:?}");
        assert!(
            lax.contains(&("example.com/a".into(), "require".into(), "v1.2.0".into())),
            "{lax:?}"
        );
    }

    #[test]
    fn a_package_is_used_where_it_stands_before_a_dot() {
        let src = "package a\nfunc f() { tax.Rate(); s.tax.Rate(); tax .Zero(); syntax.Rate(); tax() }\n";
        let at = |found: Vec<(usize, &str)>| found.into_iter().map(|(at, _)| at).collect::<Vec<_>>();
        let first = src.find("tax").unwrap();
        let spaced = src.find("tax .").unwrap();
        assert_eq!(at(PackageUses::of(src, 10, &["tax"]).at), [first, spaced]);
    }
}
