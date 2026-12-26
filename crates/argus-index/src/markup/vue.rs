//! Vue: `<script>`, `<script setup>` and `<template>`.

use super::code::{find, marks_of, trimmed, What};
use super::levels::Levels;
use super::tags::{end_of_raw, has, has_no_end, starts_tag, tag, text_of, Attribute, Plain, Tag, Value};
use super::{component_name, finish, name::pascal_case, words_of, Page, Part, Script, Top};
use std::collections::HashSet;
use std::ops::Range;

/// Elements of HTML. A component of that name is written `Button`, or differently.
const OF_HTML: &[&str] = &[
    "a",
    "abbr",
    "address",
    "area",
    "article",
    "aside",
    "audio",
    "b",
    "base",
    "bdi",
    "bdo",
    "big",
    "blockquote",
    "body",
    "br",
    "button",
    "canvas",
    "caption",
    "center",
    "cite",
    "code",
    "col",
    "colgroup",
    "data",
    "datalist",
    "dd",
    "del",
    "details",
    "dfn",
    "dialog",
    "div",
    "dl",
    "dt",
    "em",
    "embed",
    "fieldset",
    "figcaption",
    "figure",
    "font",
    "footer",
    "form",
    "h1",
    "h2",
    "h3",
    "h4",
    "h5",
    "h6",
    "head",
    "header",
    "hgroup",
    "hr",
    "html",
    "i",
    "iframe",
    "img",
    "input",
    "ins",
    "kbd",
    "label",
    "legend",
    "li",
    "link",
    "main",
    "map",
    "mark",
    "math",
    "menu",
    "meta",
    "meter",
    "nav",
    "noscript",
    "object",
    "ol",
    "optgroup",
    "option",
    "output",
    "p",
    "param",
    "picture",
    "pre",
    "progress",
    "q",
    "rp",
    "rt",
    "ruby",
    "s",
    "samp",
    "script",
    "search",
    "section",
    "select",
    "slot",
    "small",
    "source",
    "span",
    "strong",
    "style",
    "sub",
    "summary",
    "sup",
    "table",
    "tbody",
    "td",
    "template",
    "textarea",
    "tfoot",
    "th",
    "thead",
    "time",
    "title",
    "tr",
    "track",
    "u",
    "ul",
    "var",
    "video",
    "wbr",
];

/// Elements of SVG.
const OF_SVG: &[&str] = &[
    "animate",
    "animateMotion",
    "animateTransform",
    "circle",
    "clipPath",
    "defs",
    "desc",
    "ellipse",
    "filter",
    "foreignObject",
    "g",
    "image",
    "line",
    "linearGradient",
    "marker",
    "mask",
    "metadata",
    "mpath",
    "path",
    "pattern",
    "polygon",
    "polyline",
    "radialGradient",
    "rect",
    "set",
    "stop",
    "svg",
    "switch",
    "symbol",
    "text",
    "textPath",
    "tspan",
    "use",
    "view",
];

/// Components that Vue and its router bring along.
const OF_VUE: &[&str] = &[
    "BaseTransition",
    "Component",
    "KeepAlive",
    "RouterLink",
    "RouterView",
    "Slot",
    "Suspense",
    "Teleport",
    "Template",
    "Transition",
    "TransitionGroup",
];

/// Words that start a statement which is no expression.
const STATEMENTS: &[&[u8]] = &[
    b"const", b"for", b"if", b"let", b"return", b"switch", b"throw", b"try", b"var", b"while",
];

pub(super) fn script(path: &str, src: &[u8]) -> Script {
    let mut file = File {
        page: Page::new(src),
        lang: b"",
        has_markup: false,
    };
    file.read();
    let words = words_of(src, &file.page.notes.scripts);
    let File {
        mut page,
        lang,
        has_markup,
        ..
    } = file;
    for tag in std::mem::take(&mut page.tags) {
        let written = std::str::from_utf8(&src[tag.clone()]).unwrap_or("");
        if let Some(name) = component(written, &words) {
            page.component(&tag, name.as_bytes());
        }
    }
    let is_one = has_markup || !page.notes.scripts.is_empty();
    page.notes.component = is_one.then(|| component_name(path));
    let language = match lang {
        b"ts" => tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(),
        b"tsx" => tree_sitter_typescript::LANGUAGE_TSX.into(),
        _ => tree_sitter_javascript::LANGUAGE.into(),
    };
    finish(page, language, matches!(lang, b"ts" | b"tsx"))
}

/// The component that a tag renders, by the name that the script has for it: `OrderCard`
/// for `<order-card>`, `<orderCard>` and `<OrderCard>`, and `orderCard` for the first two.
/// One that no script knows can be known everywhere.
fn component(written: &str, words: &HashSet<&[u8]>) -> Option<String> {
    let is_filter = written.starts_with("fe") && written[2..].starts_with(char::is_uppercase);
    if written.contains(':') || is_filter || OF_HTML.contains(&written) || OF_SVG.contains(&written) {
        return None;
    }
    // `<Form.Field>` of `import * as Form from "./form"`
    if written.contains('.') {
        return Some(written.to_string());
    }
    let pascal = pascal_case(written);
    let length = written.chars().next().map_or(0, char::len_utf8);
    let camel = format!("{}{}", &written[..length], pascal.get(length..).unwrap_or(""));
    if [&pascal, &camel].iter().all(|name| !words.contains(name.as_bytes())) {
        return (!OF_VUE.contains(&pascal.as_str())).then_some(pascal);
    }
    Some(if words.contains(pascal.as_bytes()) {
        pascal
    } else {
        camel
    })
}

struct File<'s> {
    page: Page<'s>,
    lang: &'s [u8],
    has_markup: bool,
}

impl<'s> File<'s> {
    /// The blocks of the file, one after the other.
    fn read(&mut self) {
        let (src, end) = (self.page.src, self.page.src.len());
        let mut at = 0;
        while let Some(start) = find(src, b"<", at..end) {
            if !self.page.goes_on() {
                at = self.page.start_anew(start);
                continue;
            }
            at = start + 1;
            if src[start..].starts_with(b"<!--") {
                let close = find(src, b"-->", start + 4..end);
                let Some(close) = self.page.found(close) else {
                    continue;
                };
                at = close + 3;
                if !self.has_markup && self.page.notes.scripts.is_empty() {
                    self.page.opening_comment(start..at);
                }
            } else if starts_tag(src, start) {
                let tag = tag(src, start, self.page.limit(start), &mut Plain);
                if let Some(tag) = self.page.found(tag) {
                    at = self.block(&tag);
                }
            }
        }
    }

    /// Reads one block, and gives the place behind it.
    fn block(&mut self, tag: &Tag) -> usize {
        let (src, end) = (self.page.src, self.page.src.len());
        let name = &src[tag.name.clone()];
        let lang = text_of(src, tag, b"lang");
        if name == b"script" {
            self.page.source_of_script(tag);
            self.lang = lang.filter(|_| self.lang.is_empty()).unwrap_or(self.lang);
        }
        self.has_markup |= name == b"template";
        if tag.closes_itself {
            return tag.end;
        }
        if name == b"template" && lang.is_none_or(|lang| lang == b"html") {
            let limit = self.page.limit(tag.start);
            let template = Template {
                levels: Levels::new(),
                plain_below: None,
                file: self,
            };
            return template.read(tag.end, limit);
        }
        let close = self.page.end_of_raw(name, tag.end);
        match name {
            b"script" => {
                let (close, behind) = close.unwrap_or((end, end));
                let top = match has(src, tag, b"setup") {
                    true => Top::Component,
                    false => Top::Module,
                };
                self.page.script(Part {
                    range: tag.end..close,
                    top,
                });
                behind
            }
            _ => self.page.found(close).map_or(tag.end, |(_, behind)| behind),
        }
    }
}

struct Template<'f, 's> {
    file: &'f mut File<'s>,
    levels: Levels<'s>,
    /// `v-pre`: braces and directives are plain text in more levels than these.
    plain_below: Option<usize>,
}

impl Template<'_, '_> {
    /// Reads the markup from `at` on. Gives the place behind the end tag of the template.
    fn read(mut self, mut at: usize, limit: usize) -> usize {
        let src = self.file.page.src;
        let mut has_braces = true;
        self.levels.element(b"template", at, false);
        while let Some(next) = src[at..limit].iter().position(|b| matches!(b, b'<' | b'{')) {
            at += next;
            let rest = &src[at..limit];
            if rest.starts_with(b"{{") && has_braces {
                let close = find(src, b"}}", at + 2..limit);
                has_braces = close.is_some();
                if let Some(close) = close {
                    self.interpolation(at + 2..close);
                    at = close + 2;
                    continue;
                }
            }
            if rest.starts_with(b"<!--") {
                let Some(close) = find(src, b"-->", at + 4..limit) else {
                    break;
                };
                at = close + 3;
            } else if rest.starts_with(b"</") {
                let Some(close) = find(src, b">", at..limit) else { break };
                self.end_tag(at..close + 1);
                at = close + 1;
                if self.levels.depth() == 0 {
                    return at;
                }
            } else if starts_tag(src, at) && self.file.page.goes_on() {
                match self.file.page.found(tag(src, at, limit, &mut Plain)) {
                    Some(tag) => at = self.start_tag(&tag, limit),
                    None => at += 1,
                }
            } else {
                at += 1;
            }
        }
        if let Some(first) = self.levels.first_brace() {
            self.file.page.leave_out(first..limit);
        }
        limit
    }

    fn is_plain(&self) -> bool {
        self.plain_below.is_some()
    }

    /// `{{ order.total }}`
    fn interpolation(&mut self, inside: Range<usize>) {
        let page = &mut self.file.page;
        if self.plain_below.is_none() && page.expression(&inside).is_some() {
            page.put(inside.start - 2, b';');
            page.put(inside.end + 1, b';');
            page.piece(inside.start - 2..inside.end + 2);
        }
    }

    fn end_tag(&mut self, place: Range<usize>) {
        let src = self.file.page.src;
        let name = &src[place.start + 2..place.end - 1];
        let length = name.iter().take_while(|b| !b.is_ascii_whitespace()).count();
        if let Some(braces) = self.levels.end_element(&name[..length]) {
            self.file.page.close(&braces, place);
        }
        if self.plain_below.is_some_and(|depth| self.levels.depth() <= depth) {
            self.plain_below = None;
        }
    }

    /// Reads a start tag, and gives the place behind it.
    fn start_tag(&mut self, tag: &Tag, limit: usize) -> usize {
        let src = self.file.page.src;
        let name = &src[tag.name.clone()];
        let is_plain = self.is_plain() || has(src, tag, b"v-pre");
        let gives_names =
            |a: &Attribute| matches!(Directive::of(&src[a.name.clone()]), Directive::Each | Directive::Slot);
        let is_block = !is_plain && tag.attributes.iter().any(gives_names);
        let page = &mut self.file.page;
        if !is_plain {
            page.put(tag.start, if is_block { b'{' } else { b';' });
            page.put(tag.close, b';');
            page.tags.push(tag.name.clone());
            for attribute in &tag.attributes {
                self.attribute(attribute);
            }
        }
        if tag.closes_itself || has_no_end(name) {
            if is_block {
                self.file.page.put(tag.close, b'}');
            }
            return tag.end;
        }
        if matches!(name, b"script" | b"style") {
            // Their text is no markup.
            let brace = is_block.then_some(tag.start);
            self.file.page.close(brace.as_slice(), tag.close..tag.end);
            let close = end_of_raw(src, name, tag.end, limit);
            return self.file.page.found(close).map_or(tag.end, |(_, behind)| behind);
        }
        if is_plain && self.plain_below.is_none() {
            self.plain_below = Some(self.levels.depth());
        }
        self.levels.element(name, tag.start, is_block);
        tag.end
    }

    fn attribute(&mut self, a: &Attribute) {
        let (Value::Quoted(inside) | Value::Bare(inside)) = &a.value else {
            return;
        };
        let page = &mut self.file.page;
        let whole = a.name.start..inside.end + 1;
        let is_read = match Directive::of(&page.src[a.name.clone()]) {
            Directive::None => false,
            Directive::Each => each(page, &whole, inside).is_some(),
            Directive::Slot => slot(page, &whole, inside).is_some(),
            Directive::Handler if is_statements(page.src, inside) => page.statements(&whole, inside),
            Directive::Handler | Directive::Value => page.value(&whole, inside),
        };
        if is_read {
            page.piece(whole);
        }
    }
}

/// What an attribute is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Directive {
    /// Plain text: `class="row"`.
    None,
    /// `v-for`
    Each,
    /// `v-slot:item`, `#item`
    Slot,
    /// `@click`, `v-on:click`
    Handler,
    /// `v-if`, `:order` and any other one.
    Value,
}

impl Directive {
    fn of(name: &[u8]) -> Directive {
        let word = name.split(|b| matches!(b, b':' | b'.')).next().unwrap_or(name);
        match name.first() {
            Some(b'@') => Directive::Handler,
            Some(b'#') => Directive::Slot,
            Some(b':' | b'.') => Directive::Value,
            _ => match word {
                b"v-for" => Directive::Each,
                b"v-slot" | b"slot-scope" => Directive::Slot,
                b"v-on" => Directive::Handler,
                word if word.starts_with(b"v-") => Directive::Value,
                _ => Directive::None,
            },
        }
    }
}

/// `(order, index) in orders` as `;let order, index ;( orders)`: the names of the element,
/// and what they are taken from.
fn each(page: &mut Page, whole: &Range<usize>, inside: &Range<usize>) -> Option<()> {
    let src = page.src;
    let is_blank = |at: usize| src[at].is_ascii_whitespace();
    let joins = |at: &usize| {
        matches!(&src[*at..*at + 2], b"in" | b"of")
            && is_blank(at - 1)
            && src.get(at + 2).is_some_and(|_| is_blank(at + 2))
    };
    let joint = (inside.start + 1..inside.end.saturating_sub(2)).find(joins)?;
    let mut names = trimmed(src, inside.start..joint);
    if src[names.clone()].starts_with(b"(") && src[names.clone()].ends_with(b")") {
        names = names.start + 1..names.end - 1;
    }
    let from = joint + 2..inside.end;
    if names.is_empty() || trimmed(src, from.clone()).is_empty() {
        return None;
    }
    marks_of(src, names.clone())?;
    marks_of(src, from.clone())?;
    page.write(whole.start, b";let ");
    page.keep(names);
    page.write(joint, b";(");
    page.keep(from);
    page.put(inside.end, b')');
    Some(())
}

/// `{ order }` as `;let { order };`: what a slot gives.
fn slot(page: &mut Page, whole: &Range<usize>, inside: &Range<usize>) -> Option<()> {
    let names = trimmed(page.src, inside.clone());
    if names.is_empty() {
        return None;
    }
    marks_of(page.src, names.clone())?;
    // `#a="{ b }"` has room for `let` and no more: the blank before it takes the `;`.
    if inside.start - whole.start < 4 || !page.write(whole.start, b"let ") {
        return None;
    }
    page.end_statement(whole.start - 1);
    page.keep(names);
    page.put(inside.end, b';');
    Some(())
}

/// Whether a handler is written as statements, which are no expression: `open(); close()`.
fn is_statements(src: &[u8], inside: &Range<usize>) -> bool {
    let code = &src[trimmed(src, inside.clone())];
    let word = code.split(|b| !b.is_ascii_alphabetic()).next().unwrap_or(code);
    let Some(marks) = marks_of(src, inside.clone()) else {
        return false;
    };
    STATEMENTS.contains(&word) || marks.iter().any(|m| m.what == What::Semicolon)
}
