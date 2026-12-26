//! Astro: the frontmatter, and markup with code in it that holds markup again.
//!
//! `{posts.map((post) => <Card {...post}>{post.title}</Card>)}` is read as
//! `{posts.map((post) => [Card ,...post  ,post.title       ])}`: markup in code is an array
//! of the components that are rendered there and of all code that stands in it.

use super::code::{find, marks_of, trimmed, Code, Seen};
use super::levels::Levels;
use super::tags::{behind_blanks, has, has_no_end, starts_tag, tag, text_of, Attribute, Reads, Tag, Value};
use super::{component_name, finish, is_word, Page, Part, Script, Top};
use std::ops::Range;

/// How deep code is read that stands in the markup of other code.
const MOST_LEVELS: usize = 50;

/// How many lines are looked at that can end the frontmatter.
const MOST_FENCES: usize = 8;

/// Tags with a capital that are no component of the project.
const OF_ASTRO: [&[u8]; 2] = [b"Astro.self", b"Fragment"];

pub(super) fn script(path: &str, src: &[u8]) -> Script {
    let mut file = File {
        page: Page::new(src),
        levels: 0,
        has_markup: false,
    };
    let start = file.frontmatter();
    file.read(start);
    let File {
        mut page, has_markup, ..
    } = file;
    let is_one = has_markup || !page.notes.scripts.is_empty();
    page.notes.component = is_one.then(|| component_name(path));
    finish(page, tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(), true)
}

struct File<'s> {
    page: Page<'s>,
    /// How many pieces of code are around the place that is read.
    levels: usize,
    has_markup: bool,
}

/// The braces in a tag. What stands in them is taken while the tag is read.
struct Braces<'f, 's> {
    file: &'f mut File<'s>,
    end: usize,
}

impl Reads for Braces<'_, '_> {
    fn code(&mut self, at: usize) -> Option<usize> {
        self.file.code(at, self.end)
    }
    const BRACES: bool = true;
    const IN_QUOTES: bool = false;
    const TEMPLATES: bool = true;
}

/// Whether markup starts at a `<` in code.
fn is_markup(src: &[u8], at: usize) -> bool {
    src.get(at) == Some(&b'<') && (starts_tag(src, at) || matches!(src.get(at + 1), Some(b'>' | b'!')))
}

fn is_component(name: &[u8]) -> bool {
    let is_named_so = name.contains(&b'.') || name.first().is_some_and(u8::is_ascii_uppercase);
    is_named_so && name.iter().all(|b| is_word(*b) || *b == b'.') && !OF_ASTRO.contains(&name)
}

/// Where the first thing stands that is no blank and no comment.
fn first_sign(src: &[u8]) -> usize {
    let mut at = usize::from(src.starts_with(b"\xef\xbb\xbf")) * 3;
    loop {
        at = behind_blanks(src, at, src.len());
        let is_comment = src[at..].starts_with(b"<!--");
        match find(src, b"-->", at..src.len()).filter(|_| is_comment) {
            Some(close) => at = close + 3,
            None => return at,
        }
    }
}

impl<'s> File<'s> {
    /// Takes the code between the two lines `---` that the file starts with, and gives the
    /// place behind them.
    fn frontmatter(&mut self) -> usize {
        let src = self.page.src;
        let first = first_sign(src);
        if !src[first..].starts_with(b"---") {
            return 0;
        }
        let start = first + 3;
        let line_ends = src[start..].iter().enumerate().filter(|(_, b)| **b == b'\n');
        let lines = line_ends.map(|(at, _)| start + at + 1);
        let indent = |line: usize| src[line..].iter().take_while(|b| matches!(b, b' ' | b'\t')).count();
        let fences = lines.clone().map(|line| line + indent(line));
        let fences = fences.filter(|at| src[*at..].starts_with(b"---"));
        let fences: Vec<usize> = fences.take(MOST_FENCES).collect();
        // One in a text of the code ends nothing.
        let ends_it = |at: &&usize| marks_of(src, start..**at).is_some();
        let (end, behind) = match fences.iter().find(ends_it).or(fences.first()) {
            Some(at) => (*at, at + 3),
            // The markup starts with the first tag that starts a line.
            None => {
                let first_tag = lines.clone().find(|line| src.get(*line) == Some(&b'<'));
                first_tag.map_or((src.len(), src.len()), |line| (line - 1, line))
            }
        };
        self.page.script(Part {
            range: start..end,
            top: Top::Component,
        });
        behind
    }

    fn read(&mut self, mut at: usize) {
        let (src, end) = (self.page.src, self.page.src.len());
        while let Some(next) = src[at..].iter().position(|b| matches!(b, b'<' | b'{')) {
            at += next;
            let rest = &src[at..];
            if !self.page.goes_on() {
                at = self.page.start_anew(at);
            } else if rest.starts_with(b"{") {
                at = self.block(at);
            } else if rest.starts_with(b"<!--") {
                let close = find(src, b"-->", at + 4..end);
                at = match self.page.found(close) {
                    Some(close) => {
                        if !self.has_markup && self.page.notes.scripts.is_empty() {
                            self.page.opening_comment(at..close + 3);
                        }
                        close + 3
                    }
                    None => at + 4,
                };
            } else if starts_tag(src, at) {
                at = self.start_tag(at);
            } else {
                at += 1;
            }
        }
    }

    /// Code of the markup, as a block: `{title}`.
    fn block(&mut self, at: usize) -> usize {
        let limit = self.page.limit(at);
        let close = self.code(at + 1, limit);
        let Some(close) = self.page.found(close) else {
            self.page.blank(at..limit);
            return at + 1;
        };
        self.has_markup = true;
        self.braces(&(at + 1..close));
        close + 1
    }

    /// Puts what was taken between two braces in a block.
    fn braces(&mut self, inside: &Range<usize>) {
        let code = trimmed(self.page.src, inside.clone());
        if self.page.src[code.clone()].starts_with(b"...") {
            self.page.blank(code.start..code.start + 3);
        }
        if !code.is_empty() {
            // `a={b} {c}`: the value before is a statement without an end.
            self.page.end_statement(inside.start.saturating_sub(2));
            self.page.put(inside.start - 1, b'{');
            self.page.put(inside.end, b'}');
            self.page.piece(inside.start - 1..inside.end + 1);
        }
    }

    /// Reads a start tag in the markup of the file, and gives the place behind it.
    fn start_tag(&mut self, at: usize) -> usize {
        let src = self.page.src;
        let limit = self.page.limit(at);
        let tag = tag(src, at, limit, &mut Braces { file: self, end: limit });
        let Some(tag) = self.page.found(tag) else {
            self.page.blank(at..limit);
            return at + 1;
        };
        let name = &src[tag.name.clone()];
        self.page.put(tag.start, b';');
        self.page.put(tag.close, b';');
        if is_component(name) {
            self.page.component(&tag.name, name);
        }
        for attribute in &tag.attributes {
            self.attribute(attribute);
        }
        self.has_markup |= name != b"style";
        if name == b"script" {
            self.page.source_of_script(&tag);
        }
        if tag.closes_itself || !(matches!(name, b"script" | b"style") || has(src, &tag, b"is:raw")) {
            return tag.end;
        }
        let close = self.page.end_of_raw(name, tag.end);
        let Some((close, behind)) = self.page.found(close) else {
            return tag.end;
        };
        if name == b"script" {
            self.client_script(&tag, close);
        }
        behind
    }

    /// `<script>` runs in the browser, and has names of its own: `{ … }`.
    fn client_script(&mut self, tag: &Tag, close: usize) {
        let src = self.page.src;
        let kind = text_of(src, tag, b"type").unwrap_or_default();
        let is_code = matches!(kind, b"" | b"module" | b"text/javascript" | b"text/typescript");
        if is_code && !has(src, tag, b"src") && !trimmed(src, tag.end..close).is_empty() {
            self.page.put(tag.start, b'{');
            self.page.script(Part {
                range: tag.end..close,
                top: Top::Component,
            });
            self.page.put(close + 2, b'}');
        }
    }

    fn attribute(&mut self, a: &Attribute) {
        match &a.value {
            Value::Code(inside) if a.name.is_empty() => self.braces(inside),
            Value::Code(inside) if !trimmed(self.page.src, inside.clone()).is_empty() => {
                self.page.put(inside.start - 1, b'(');
                self.page.put(inside.end, b')');
                self.page.end_before(a.name.start..inside.start - 1);
                self.page.piece(inside.start - 1..inside.end + 1);
            }
            Value::Mixed(parts) => parts.iter().for_each(|inside| self.braces(inside)),
            Value::Template(whole) => {
                self.page.keep(whole.clone());
                self.page.put(whole.start - 1, b';');
                self.page.piece(whole.clone());
            }
            _ => {}
        }
    }

    /// Takes the code that starts at `at` up to the brace that closes it, with the markup in
    /// it. Gives where the brace stands.
    fn code(&mut self, at: usize, end: usize) -> Option<usize> {
        if self.levels == MOST_LEVELS {
            return None;
        }
        self.levels += 1;
        let close = self.code_and_markup(at, end);
        self.levels -= 1;
        close
    }

    fn code_and_markup(&mut self, at: usize, end: usize) -> Option<usize> {
        let src = self.page.src;
        let mut code = Code::new(src, at..end);
        let mut from = at;
        loop {
            match code.next()? {
                Seen::End(close) if src[close] == b'}' => {
                    self.page.keep(from..close);
                    return Some(close);
                }
                Seen::Tag(at) if is_markup(&src[..end], at) => {
                    self.page.keep(from..at);
                    from = self.markup(at, end)?;
                    code.go_on(from);
                }
                Seen::Tag(_) => code.pass(),
                Seen::End(_) | Seen::Over => return None,
            }
        }
    }

    /// Markup in code, as an array. Gives the place behind it.
    fn markup(&mut self, start: usize, end: usize) -> Option<usize> {
        let src = &self.page.src[..end];
        let mut open = Levels::new();
        let mut at = start;
        loop {
            let rest = &src[at..end];
            if rest.starts_with(b"{") {
                let close = self.code(at + 1, end)?;
                self.page.put(at, b',');
                at = close + 1;
            } else if rest.starts_with(b"<!--") {
                at = find(src, b"-->", at + 4..end)? + 3;
            } else if rest.starts_with(b"</") {
                let close = find(src, b">", at..end)?;
                open.end_element(&src[trimmed(src, at + 2..close)]);
                at = close + 1;
            } else if rest.starts_with(b"<>") {
                open.element(b"", at, false);
                at += 2;
            } else if starts_tag(src, at) {
                at = self.element(at, end, &mut open)?;
            } else {
                at += 1;
            }
            if open.depth() > 0 {
                at += src[at..end].iter().position(|b| matches!(b, b'<' | b'{'))?;
                continue;
            }
            // Elements beside each other are one array.
            let next = behind_blanks(src, at, end);
            if !is_markup(src, next) {
                break;
            }
            at = next;
        }
        self.page.put(start, b'[');
        self.page.put(at - 1, b']');
        Some(at)
    }

    /// The start tag of an element in such markup. Gives the place behind it.
    fn element(&mut self, at: usize, end: usize, open: &mut Levels<'s>) -> Option<usize> {
        let src = self.page.src;
        let tag = tag(src, at, end, &mut Braces { file: self, end })?;
        let name = &src[tag.name.clone()];
        if is_component(name) {
            self.page.put(tag.start, b',');
            self.page.keep(tag.name.clone());
            self.page.notes.tags.insert(tag.name.start);
        }
        for attribute in &tag.attributes {
            match &attribute.value {
                Value::Code(inside) => self.page.put(inside.start - 1, b','),
                Value::Mixed(parts) => parts.iter().for_each(|inside| self.page.put(inside.start - 1, b',')),
                Value::Template(whole) => {
                    self.page.keep(whole.clone());
                    self.page.put(whole.start - 1, b',');
                }
                _ => {}
            }
        }
        if tag.closes_itself || has_no_end(name) {
            return Some(tag.end);
        }
        if matches!(name, b"script" | b"style") || has(src, &tag, b"is:raw") {
            let (_, behind) = self.page.end_of_raw(name, tag.end)?;
            return Some(behind).filter(|at| *at <= end);
        }
        open.element(name, tag.start, false);
        Some(tag.end)
    }
}
